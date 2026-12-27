//! `/autofix`: binding a session to its pull request (GitHub) or merge
//! request (GitLab), and Auto-fix itself (spec SESSIONMENU M4-M5,
//! FR-14 to FR-22).
//!
//! A binding is stored against the top-level session. `github_create_pr`,
//! `gitlab_create_mr` and a `Bash` call running `gh pr create` /
//! `glab mr create` create it automatically; `/autofix bind` creates it
//! for a request that already exists. Lookups go through
//! `codemason_agent::project::requests`, run off the UI thread, and report back
//! as an `AgentNotice` in the session that asked.
//!
//! With Auto-fix on, the watcher (`codemason_agent::autofix`) publishes
//! `Event::AutofixTrigger`; [`App::handle_autofix_trigger`] sends its prompt
//! to the bound session as a user message, or queues it when that session
//! is busy, opening the session in the background when it is not open.

use std::path::Path;
use std::sync::Arc;

use codemason_agent::agent::AgentInfo;
use codemason_agent::autofix::request_label;
use codemason_agent::event::RequestIdentity;
use codemason_agent::project::requests::{BindOutcome, BindTarget, RequestInfo, bind_session};
use codemason_agent::project::{ProjectRemote, RemoteKind};
use codemason_agent::session::processor::SessionProcessor;
use codemason_storage::SessionRequest;

use super::App;
use super::helpers::from_cmd;
use crate::autofix_panel::AutofixMode;
use crate::session_map::{Outcome, autofix_text, spec_is_paused};

/// How often the Auto-fix panel re-reads the bindings and the watcher
/// heartbeat while it is shown. The watcher stores its heartbeat once a poll
/// (tens of seconds), so a slower read than the housekeeping pass is plenty.
pub const AUTOFIX_PANEL_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);

/// How often the same read runs while the panel is hidden, when only the
/// status bar's Auto-fix line uses it. The watcher records at most once a poll
/// (30 s at the shortest), and every key that changes a binding here asks for
/// a read at once, so a slower cadence loses nothing the bar shows.
pub const AUTOFIX_STATUS_REFRESH: std::time::Duration = std::time::Duration::from_secs(15);

/// What `/autofix bind` should look the request up by, decided on the thread
/// that took the key.
///
/// The branch a session works on is in its checkout record, which is one
/// indexed read; what a directory has checked out is a `git` process. The
/// second is only asked for on the worker that needs the branch, so a key press
/// never waits for git.
#[derive(Debug, Clone, PartialEq, Eq)]
enum BindLookup {
    /// This request number.
    Number(u64),
    /// This branch, as the session's own checkout record named it.
    Branch(String),
    /// Whatever the session's directory has checked out.
    CheckedOutBranch,
}

/// `/autofix help` text.
pub(crate) const AUTOFIX_HELP: &str = "## /autofix - Pull/merge request binding\n\n\
| Subcommand | Description |\n|---|---|\n\
| `/autofix` or `/autofix status` | Show the PR/MR this session is bound to; when none, look for an open one on the session branch |\n\
| `/autofix bind` | Bind the single open PR/MR of the session branch |\n\
| `/autofix bind <number or URL>` | Bind that PR/MR (`12`, `#12`, `!12` or its web URL) |\n\
| `/autofix unbind` | Remove the binding |\n\
| `/autofix on` / `/autofix off` | Turn Auto-fix on or off: wake this session when CI fails, the PR/MR conflicts, or a reviewer comments |\n\
| `/autofix merge on` / `/autofix merge off` | Turn Auto-merge on or off: merge the PR/MR once checks are green, it has no conflicts and every review thread is resolved (turning it on also turns Auto-fix on) |\n\
| `/autofix help` | Show this help |\n\n\
A PR or MR the agent opens with `github_create_pr` / `gitlab_create_mr`, or with \
`gh pr create` / `glab mr create` in a shell, is bound automatically. \
Auto-fix never force-pushes, and merges only when Auto-merge is on; its wake-up tells the agent to resolve \
the review threads it has addressed, and to end the turn once the work is done (or \
there was nothing to act on) rather than wait for CI itself: the watcher wakes the \
session again. After \
`vcs.autofix.max_attempts` wake-ups for one kind on one commit, or \
`vcs.autofix.max_total_attempts` across all commits, it pauses until `/autofix on`.";

/// Reads a request reference: `12`, `#12`, `!12`, or a web URL ending in
/// `/pull/12` (GitHub) or `/-/merge_requests/12` (GitLab).
///
/// # Arguments
///
/// * `arg` - the reference as typed.
/// * `remote` - the session's project remote; a URL must name its host
///   and repository.
///
/// # Errors
///
/// Returns a user-facing message when `arg` is not a request reference or
/// a URL points at another repository.
pub fn parse_request_ref(arg: &str, remote: &ProjectRemote) -> Result<u64, String> {
    let arg = arg.trim();
    let noun = remote.kind.noun();
    if arg.contains("://") {
        let marker = noun.url_marker;
        let lower = arg.to_ascii_lowercase();
        let url_host = lower
            .split_once("://")
            .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
            .map(host_name)
            .unwrap_or_default();
        if url_host != host_name(&remote.host.to_ascii_lowercase()) {
            return Err(format!(
                "`{arg}` is not on {}, this project's host",
                remote.host
            ));
        }
        let (before, after) = lower
            .split_once(marker)
            .ok_or_else(|| format!("`{arg}` is not a {} URL", noun.long))?;
        // The repository is the whole path between the host and the marker, not
        // a suffix of it: `https://github.com/x/acme/app/pull/12` ends with
        // `/acme/app` but names another repository (and a different number 12).
        let repo = remote.path.to_ascii_lowercase();
        let named = before
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .map(|(_, path)| path.trim_end_matches('/'))
            .unwrap_or_default();
        if named != repo {
            return Err(format!("`{arg}` is not a {} of {}", noun.long, remote.path));
        }
        let digits = after.split(['/', '?', '#']).next().unwrap_or_default();
        // Same floor as the bare-number path below: the forges number their
        // requests from 1, so `/pull/0` names nothing and must not be looked
        // up (and then bound) as request 0.
        return digits
            .parse()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| format!("`{arg}` has no {} number", noun.short));
    }
    arg.trim_start_matches(['#', '!'])
        .parse()
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| format!("`{arg}` is not a {} number", noun.short))
}

/// A URL or remote host without user info, port or a leading `www.`.
fn host_name(host: &str) -> &str {
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    host.strip_prefix("www.").unwrap_or(host)
}

/// `PR #12` / `MR !5` for a stored binding.
pub(crate) fn label_of(request: &SessionRequest) -> String {
    request_label(RemoteKind::parse(&request.forge), request.number)
}

/// `PR #12` / `MR !5` for a looked-up request.
fn label_for(kind: RemoteKind, info: &RequestInfo) -> String {
    request_label(Some(kind), info.number)
}

/// The notice text for a finished `/autofix bind`.
///
/// Public so its wording can be tested without a live forge: a request that is
/// already merged or closed is bound but never polled (the watcher's watch
/// list wants an `open` one), and the notice says so rather than reporting a
/// plain success for a binding that can never fire.
pub fn bind_message(kind: RemoteKind, branch: Option<&str>, outcome: &BindOutcome) -> String {
    let noun = kind.noun();
    match outcome {
        BindOutcome::Bound(info) => {
            // A request that is already merged or closed is bound but never
            // polled (`is_watched` wants `open`), so a plain success would
            // describe a binding that can never fire.
            let note = closed_note(info.state.as_str(), "watch");
            format!(
                "Bound to {} \"{}\" ({}) {}{note}",
                label_for(kind, info),
                info.title,
                info.state.as_str(),
                info.web_url
            )
        }
        BindOutcome::NoneOpen => format!(
            "No open {} has `{}` as its source branch.",
            noun.long,
            branch.unwrap_or_default()
        ),
        BindOutcome::Several(open) => {
            let list = open
                .iter()
                .map(|info| format!("{} \"{}\"", label_for(kind, info), info.title))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "Several open {}s have `{}` as source: {list}. Use /autofix bind <number>.",
                noun.long,
                branch.unwrap_or_default()
            )
        }
    }
}

/// What `/autofix on|off` and the Auto-merge toggle report when the binding
/// they read was removed before their write landed.
const NO_LONGER_BOUND: &str = "this session is no longer bound to a pull or merge request";

/// The error a command returns when the session has no bound request, naming
/// the command that binds one.
pub(crate) const NOT_BOUND: &str =
    "this session is not bound to a pull or merge request (/autofix bind)";

/// The tail of a confirmation when the bound request is not open.
///
/// A merged or closed request is bound but never polled, so a plain success
/// would describe a binding that can never fire. `verb` is the work there is
/// nothing to do (`watch`, `merge`).
fn closed_note(state: &str, verb: &str) -> String {
    if state == "open" {
        String::new()
    } else {
        format!(" It is {state}, so there is nothing to {verb}.")
    }
}

impl App {
    /// The request the top-level session of `id` is bound to.
    ///
    /// # Returns
    ///
    /// `Ok(Some(request))` when it is bound, `Ok(None)` when it is not, and
    /// `Err` when the binding could not be read. The three answers are kept
    /// apart on purpose: an unreadable query reported as "not bound" lets a
    /// broken database read as a session with nothing to remove, and every
    /// surface that says so is wrong in the same way.
    ///
    /// # Errors
    ///
    /// Returns the storage error text when the binding could not be read.
    pub(crate) fn session_request_of(&self, id: &str) -> Result<Option<SessionRequest>, String> {
        let root = self
            .storage
            .root_session_id(id)
            .map_err(|e| format!("the session binding could not be read: {e}"))?;
        self.storage
            .session_request(&root)
            .map_err(|e| format!("the session binding could not be read: {e}"))
    }

    /// The request the top-level session of `id` is bound to, logging a failed
    /// read instead of reporting it.
    ///
    /// Only for a surface that has nowhere to put an error and whose worst case
    /// is a missing menu row; anything that reports to the reader calls
    /// [`App::session_request_of`] and says what went wrong.
    pub(crate) fn session_request_logged(&self, id: &str) -> Option<SessionRequest> {
        match self.session_request_of(id) {
            Ok(request) => request,
            Err(e) => {
                tracing::warn!(error = %e, session_id = id, "could not read session binding");
                None
            }
        }
    }

    /// The focused session's id.
    fn autofix_session_id(&self) -> Result<String, String> {
        self.session
            .session_id
            .clone()
            .ok_or_else(|| "no session is open".to_string())
    }

    /// The branch session `id`'s own checkout record names, if it names one.
    ///
    /// This is the record a session started with `/session new --branch`
    /// carries, and it answers without asking the checkout. A session opened on
    /// a plain directory has no branch here: what that directory has checked out
    /// is a `git` process, which [`current_branch`] reads on the worker that
    /// needs it rather than on the thread the reader pressed the key on.
    fn recorded_branch(&self, id: &str) -> Option<String> {
        self.storage
            .session_checkout(id)
            .unwrap_or_else(|e| {
                tracing::debug!(error = %e, id, "autofix: session checkout unreadable");
                None
            })
            .and_then(|c| c.branch)
    }

    /// The directory whose checkout answers for the focused session's branch
    /// when its record names none.
    pub(crate) fn branch_directory(&self) -> std::path::PathBuf {
        if self.session.directory.as_os_str().is_empty() {
            self.cwd_path.clone()
        } else {
            self.session.directory.clone()
        }
    }

    /// The focused project's remote and an API client for it.
    fn autofix_source(
        &self,
    ) -> Result<
        (
            ProjectRemote,
            codemason_agent::project::requests::RequestSource,
        ),
        String,
    > {
        let project = self.focused_project()?;
        let remote = project.remote.ok_or_else(|| {
            format!(
                "project **{}** has no GitHub or GitLab remote",
                project.name
            )
        })?;
        let source = self
            .request_counts
            .source_for(&remote)
            .ok_or_else(|| format!("no {} credentials for {}", remote.kind, remote.host))?;
        Ok((remote, source))
    }

    /// Runs a bind lookup off the UI thread and reports the result as a
    /// notice in session `notice_session`.
    fn spawn_bind(&self, notice_session: String, lookup: BindLookup) -> Result<(), String> {
        let (remote, source) = self.autofix_source()?;
        let runtime = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
        let storage = Arc::clone(&self.storage);
        let events = Arc::clone(&self.event_bus);
        let directory = self.branch_directory();
        let autofix_default = self
            .session_processor
            .load_config_cached()
            .vcs
            .autofix
            .default_on();
        runtime.spawn(async move {
            let target = match lookup {
                BindLookup::Number(number) => BindTarget::Number(number),
                BindLookup::Branch(branch) => BindTarget::Branch(branch),
                BindLookup::CheckedOutBranch => {
                    // Reading a checkout's branch is a `git` process: it runs
                    // here, not on the thread that asked for the bind.
                    match current_branch(&directory) {
                        Some(branch) => BindTarget::Branch(branch),
                        None => {
                            events.publish(codemason_agent::event::Event::AgentNotice {
                                session_id: notice_session,
                                message: "This session is not on a branch; use \
                                          /autofix bind <number>."
                                    .to_string(),
                            });
                            return;
                        }
                    }
                }
            };
            let branch = match &target {
                BindTarget::Branch(branch) => Some(branch.clone()),
                BindTarget::Number(_) => None,
            };
            let message = match bind_session(
                &storage,
                &notice_session,
                &source,
                &remote,
                target,
                autofix_default,
            )
            .await
            {
                Ok(outcome) => bind_message(remote.kind, branch.as_deref(), &outcome),
                Err(e) => format!("/autofix bind failed: {e}"),
            };
            // The binding row was written here, after the command returned
            // and the sidebar refreshed, so the sidebar glyph and the Auto-fix
            // tab count need telling that it changed.
            events.publish(codemason_agent::event::Event::SessionUpdated {
                session_id: notice_session.clone(),
            });
            events.publish(codemason_agent::event::Event::AgentNotice {
                session_id: notice_session,
                message,
            });
        });
        Ok(())
    }

    /// `/autofix bind [number|url]`.
    fn autofix_bind(&mut self, arg: &str) -> Result<String, String> {
        let id = self.autofix_session_id()?;
        // The last Auto-fix summary describes the request being replaced.
        self.forget_autofix_summary(&id);
        let project = self.focused_project()?;
        let remote = project.remote.ok_or_else(|| {
            format!(
                "project **{}** has no GitHub or GitLab remote",
                project.name
            )
        })?;
        let noun = remote.kind.noun();
        if arg.is_empty() {
            // The session's own record answers for a session started on a
            // branch; when it names none, the directory's checkout does, and
            // reading that is a `git` process the bind's worker runs (D-01).
            return match self.recorded_branch(&id) {
                Some(branch) => {
                    self.spawn_bind(id, BindLookup::Branch(branch.clone()))?;
                    Ok(format!(
                        "Looking for the open {} of `{branch}`...",
                        noun.long
                    ))
                }
                None => {
                    self.spawn_bind(id, BindLookup::CheckedOutBranch)?;
                    Ok(format!(
                        "Looking for the open {} of this session's branch...",
                        noun.long
                    ))
                }
            };
        }
        let number = parse_request_ref(arg, &remote)?;
        self.spawn_bind(id, BindLookup::Number(number))?;
        Ok(format!(
            "Looking up {} {}{number}...",
            noun.short, noun.sigil
        ))
    }

    /// Drops the status-bar Auto-fix summary of the binding session `id`
    /// belongs to, once that binding is replaced or removed.
    fn forget_autofix_summary(&mut self, id: &str) {
        match self.storage.root_session_id(id) {
            Ok(root) => {
                self.autofix_status.remove(&root);
            }
            Err(e) => tracing::debug!(error = %e, id, "autofix: root session unknown"),
        }
    }

    /// Stop watching the pull/merge request of session `session_id`: drop the
    /// session's binding, forget its status-bar summary and mark the sidebar
    /// and the Auto-fix panel stale, so the request leaves both the sidebar's
    /// watch list and the panel's rows. The request itself is untouched: no
    /// state is pushed to the forge and nothing is closed.
    ///
    /// This is the one place a binding is dropped, so `/autofix unbind` and
    /// the Auto-fix panel's *Remove* row action agree on what "no longer
    /// watched" means. It sets no status line: its caller owns the wording.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the session whose request to stop watching; a
    ///   sub-agent's id resolves to the root session that holds the binding.
    /// * `expected` - the request the caller means to unbind, as
    ///   `(forge, host, repo, number)`, or `None` to unbind whatever the
    ///   session is bound to. A dialog passes it: a background bind can replace
    ///   the session's request while the dialog is open, and answering it must
    ///   not unbind a request the reader never saw.
    ///
    /// # Returns
    ///
    /// `Ok(Some(label))` with the label of the request that was unbound
    /// (`PR #12` / `MR !5`), `Ok(None)` when the session was not bound or is
    /// now bound to a different request, or `Err` when the binding could not
    /// be read or cleared.
    ///
    /// The identity check and the delete are one statement in the storage
    /// layer ([`codemason_storage::Storage::clear_session_request_if`]), not a
    /// read followed by a write: a background bind that lands between the two
    /// would otherwise be the request removed, which is the very case
    /// `expected` exists to prevent.
    pub fn remove_autofix_binding(
        &mut self,
        session_id: &str,
        expected: Option<(&str, &str, &str, u64)>,
    ) -> Result<Option<String>, String> {
        let root = self
            .storage
            .root_session_id(session_id)
            .map_err(|e| e.to_string())?;
        let Some(request) = self.session_request_of(session_id)? else {
            return Ok(None);
        };
        let removed = self
            .storage
            .clear_session_request_if(&root, expected)
            .map_err(|e| e.to_string())?;
        if !removed {
            return Ok(None);
        }
        self.autofix_status.remove(&root);
        self.sidebar.dirty = true;
        self.autofix_panel_read_at = None;
        // The card goes with the dialog that removed it: the app knows the
        // request is no longer watched, so it does not need a read to tell it.
        self.autofix_panel.forget_session(&root);
        // A read that is under way can have found it still. It leaves its result
        // where nobody looks.
        self.autofix_panel_read = Arc::default();
        Ok(Some(label_of(&request)))
    }

    /// Arm the confirmation that stops watching a session's request, from the
    /// Auto-fix panel's *Remove* card action.
    ///
    /// The panel draws one card per binding it read a moment ago, so the
    /// session can have been unbound (or deleted) since. Rather than arming a
    /// dialog that would then report there was nothing to remove, a session
    /// with no binding arms nothing and says so.
    ///
    /// The request's identity (`host`, `repo`, `number`) goes into the pending
    /// action as well as its label, so an answer given after a background bind
    /// replaced the request unbinds nothing: see
    /// [`App::remove_autofix_binding`].
    ///
    /// # Arguments
    ///
    /// * `session_id` - the bound session whose request the menu was opened
    ///   on; the panel's cards carry root session ids already.
    pub fn open_autofix_remove(&mut self, session_id: &str) {
        let request = match self.session_request_of(session_id) {
            Ok(Some(request)) => request,
            Ok(None) => {
                self.status = "autofix: nothing to remove (not bound)".to_string();
                return;
            }
            Err(e) => {
                self.status = format!("autofix: {e}");
                return;
            }
        };
        self.open_row_action(super::RowAction::RemoveAutofix {
            session_id: session_id.to_string(),
            forge: request.forge.clone(),
            host: request.host.clone(),
            repo: request.repo.clone(),
            number: request.number,
            label: label_of(&request),
        });
    }

    /// `/autofix unbind`.
    fn autofix_unbind(&mut self) -> Result<String, String> {
        let id = self.autofix_session_id()?;
        match self.remove_autofix_binding(&id, None)? {
            Some(label) => Ok(format!("Unbound from {label}.")),
            None => Ok("This session is not bound to a pull or merge request.".to_string()),
        }
    }

    /// `/autofix status`.
    fn autofix_status(&self) -> Result<String, String> {
        let id = self.autofix_session_id()?;
        if let Some(request) = self.session_request_of(&id)? {
            let state = self
                .storage
                .session_autofix(&request.session_id)
                .map_err(|e| e.to_string())?
                .unwrap_or_default();
            // The watcher skips an archived session's binding, so a report that
            // leaves this out says "Auto-fix: on" for a request nothing polls -
            // the one answer the panel and `autofix_status` both already give.
            let archived = self
                .storage
                .get_session(&request.session_id)
                .map_err(|e| format!("the session's archive state could not be read: {e}"))?
                .is_some_and(|row| row.archived_at.is_some());
            return Ok(format!(
                "Bound to {} \"{}\" ({} on {}, last seen {})\n\n{}\n\n{}",
                label_of(&request),
                request.title,
                request.repo,
                request.forge,
                request.state,
                request.web_url,
                autofix_lines(&self.storage, &request, &state, archived)
            ));
        }
        // Not bound: offer the branch's open request, if there is one. The
        // session's own record names the branch for a session started on one;
        // otherwise what the directory has checked out does, and the worker
        // reads that (`git`, off this thread).
        let branch = self.recorded_branch(&id);
        let named = branch
            .as_deref()
            .map_or_else(|| "this session's branch".to_string(), |b| format!("`{b}`"));
        match self.spawn_bind_offer(id, branch) {
            Ok(()) => Ok(format!(
                "Not bound. Looking for an open request on {named}..."
            )),
            // The session is genuinely not bound, and the lookup that would
            // offer one failed. Reporting only the reassuring half is how "no
            // credentials" came to read as "nothing to bind".
            Err(reason) => Err(format!(
                "Not bound, and looking for an open request on {named} failed: {reason}"
            )),
        }
    }

    /// Looks for open requests of the session's branch without binding, and
    /// reports how to bind one.
    ///
    /// # Arguments
    ///
    /// * `notice_session` - the session the answer is published to.
    /// * `branch` - the branch its checkout record names, or `None` to read the
    ///   one its directory has checked out (`git`, on the worker).
    fn spawn_bind_offer(
        &self,
        notice_session: String,
        branch: Option<String>,
    ) -> Result<(), String> {
        let (remote, source) = self.autofix_source()?;
        let runtime = tokio::runtime::Handle::try_current().map_err(|e| e.to_string())?;
        let events = Arc::clone(&self.event_bus);
        let directory = self.branch_directory();
        runtime.spawn(async move {
            let Some(branch) = branch.or_else(|| current_branch(&directory)) else {
                events.publish(codemason_agent::event::Event::AgentNotice {
                    session_id: notice_session,
                    message: "Not bound. This session is not on a branch.".to_string(),
                });
                return;
            };
            let noun = remote.kind.noun();
            let message = match codemason_agent::project::requests::open_requests_for_branch(
                &source, &remote, &branch,
            )
            .await
            {
                Ok(open) if open.is_empty() => {
                    format!("No open {} has `{branch}` as its source branch.", noun.long)
                }
                Ok(open) => open
                    .iter()
                    .map(|info| {
                        format!(
                            "Open {} \"{}\" on `{branch}`: /autofix bind {}",
                            label_for(remote.kind, info),
                            info.title,
                            info.number
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
                Err(e) => format!("/autofix status lookup failed: {e}"),
            };
            events.publish(codemason_agent::event::Event::AgentNotice {
                session_id: notice_session,
                message,
            });
        });
        Ok(())
    }

    /// Dispatches `/autofix <sub> [args]`.
    pub(crate) fn handle_autofix_command(&mut self, args: &str) {
        let (sub, rest) = args
            .split_once(char::is_whitespace)
            .map_or((args, ""), |(s, r)| (s, r.trim()));
        let result = match sub {
            "" | "status" => self.autofix_status(),
            "bind" => self.autofix_bind(rest),
            "unbind" => no_autofix_argument(sub, rest).and_then(|()| self.autofix_unbind()),
            "on" | "off" => no_autofix_argument(sub, rest).and_then(|()| {
                self.autofix_session_id()
                    .and_then(|id| self.set_session_autofix(&id, sub == "on"))
            }),
            "merge" => match rest {
                "on" | "off" => self
                    .autofix_session_id()
                    .and_then(|id| self.set_session_automerge(&id, rest == "on")),
                _ => Err(format!(
                    "`/autofix merge` takes `on` or `off` (got `{rest}`): /autofix merge on"
                )),
            },
            // Its own argument is not part of the command: `/autofix help me`
            // asks for help with `me`, and gets the help text.
            "help" => Ok(AUTOFIX_HELP.to_string()),
            other => Err(format!(
                "unknown subcommand `{other}` (/autofix help lists them)"
            )),
        };
        let shown = if sub.is_empty() { "status" } else { sub };
        // Every arm reports its failure in the transcript, not only in the
        // status line: a status line is replaced by the next one, so
        // `/autofix bind nonsense` said nothing that could still be read a
        // moment later.
        let body = match result {
            Ok(text) => text,
            Err(message) => format!("[err] {message}"),
        };
        self.append_assistant_text(&from_cmd(&format!("autofix {shown}"), &body));
        self.status = format!("autofix: {shown}");
        self.sidebar.dirty = true;
    }
}

/// Refuses a trailing argument `rest` for subcommand `sub`, which takes none.
///
/// `/autofix unbind now` used to unbind, dropping the word it did not read. A
/// subcommand that takes no argument says so instead of acting on a guess.
///
/// # Arguments
///
/// * `sub` - the subcommand, for the message.
/// * `rest` - everything after it.
///
/// # Errors
///
/// Returns a message naming the argument it will not ignore.
fn no_autofix_argument(sub: &str, rest: &str) -> Result<(), String> {
    if rest.is_empty() {
        return Ok(());
    }
    Err(format!(
        "`/autofix {sub}` takes no argument (got `{rest}`); /autofix help lists the subcommands"
    ))
}

/// Starts Auto-fix polling for a process that has no [`App`] in front of it.
///
/// Auto-fix is a per-process background task, not a window feature: a bound
/// request is watched wherever a session runs. The GUI reaches the watcher
/// through [`App::start_autofix_watcher`], but `cdmn serve` and `cdmn run`
/// build no `App`, and leaving them out meant Auto-fix never polled at all
/// headless - in a product whose documentation says a bound request is
/// watched.
///
/// The returned handles carry a subscription to the watcher's wake-ups, taken
/// here *before* the watcher's first poll. That order is the whole point: the
/// watcher records an item as handled the moment it publishes it, so a wake-up
/// nobody is listening for is not delivered later, it is lost - the item reads
/// as already reported on every following poll and the corrective turn the user
/// asked for never runs. A front end that starts a watcher must therefore call
/// [`HeadlessAutofix::spawn_consumer`]; one that does not is better off never
/// starting the watcher at all.
///
/// Returns the handles a caller needs to wake the watcher or read whether it
/// is scanning now; the task itself runs for the life of the process.
///
/// # Arguments
///
/// * `storage` - bindings and trigger records.
/// * `event_bus` - where triggers are published.
/// * `config` - the loaded configuration; `vcs.autofix` sets the cadence and
///   the attempt cap, `vcs.github.hosts` the enterprise endpoints, and
///   `vcs.review.enabled` whether automatic first reviews run.
/// * `session_processor` - the processor whose agent manager the reviewer runs
///   reviews through (spec `prreview` FR-012). A front end with no agent manager
///   running starts a watcher that polls but reviews nothing.
///
/// # Returns
///
/// `None` when there is no async runtime to spawn the watcher on (the caller
/// is not in a position to poll, and nothing was started); otherwise the wake
/// and polling handles.
#[must_use]
pub fn start_headless_autofix(
    storage: Arc<codemason_storage::Storage>,
    event_bus: Arc<codemason_agent::event::EventBus>,
    config: &codemason_config::Config,
    session_processor: &Arc<SessionProcessor>,
) -> Option<HeadlessAutofix> {
    if tokio::runtime::Handle::try_current().is_err() {
        return None;
    }
    // Before the watcher can publish anything, so its very first poll cannot
    // run ahead of the subscription (see the note above).
    let triggers = event_bus.subscribe();
    let counts = Arc::new(
        codemason_agent::project::requests::PullRequestCounts::new(
            Arc::clone(&storage),
            Arc::clone(&event_bus),
        )
        .with_github_hosts(config.vcs.github.hosts.clone()),
    );
    let mut watcher = codemason_agent::autofix::AutofixWatcher::new(
        Arc::clone(&storage),
        event_bus,
        Arc::new(move |remote| counts.source_for(remote)),
        &config.vcs.autofix,
    );
    // spec `prreview` FR-012, NFR-002: the reviewer runs the automatic first
    // review of a pull request the watcher finds unreviewed. A headless process
    // has no `/review` command, so this reviewer is the only one here. The
    // switch is handed over with the reviewer: without one no automatic review
    // could start, and a review-enabled watcher would hold the ready verdict
    // (FR-033) with nothing able to release it. `vcs.review.enabled` is read
    // from the same loaded configuration as `vcs.autofix`, which a headless
    // front end reads once at startup.
    if let Some(agent_manager) = session_processor.agent_manager.get() {
        let enabled = config.vcs.review.enabled();
        watcher = watcher
            .with_reviewer(Arc::new(codemason_agent::pr_review::PrReviewer::new(
                Arc::clone(&storage),
                Arc::clone(agent_manager),
            )))
            .with_review_enabled(move || enabled);
    }
    let handles = HeadlessAutofix {
        wake: watcher.wake_handle(),
        polling: watcher.polling_handle(),
        storage,
        triggers,
    };
    // Runs for the life of the process, exactly as the GUI's does.
    drop(watcher.spawn());
    Some(handles)
}

/// The handles [`start_headless_autofix`] returns for a running watcher.
pub struct HeadlessAutofix {
    /// Ask the watcher to poll now instead of waiting for its next tick.
    pub wake: Arc<tokio::sync::Notify>,
    /// Whether a poll is running right now.
    pub polling: Arc<std::sync::atomic::AtomicBool>,
    /// The database the wake-ups are about, for the consumer's binding checks.
    storage: Arc<codemason_storage::Storage>,
    /// Wake-ups published by the watcher, subscribed when it was started.
    triggers: tokio::sync::broadcast::Receiver<codemason_agent::event::Event>,
}

impl HeadlessAutofix {
    /// Runs the corrective turns this watcher's wake-ups ask for, and returns
    /// the handle that reports when they are done.
    ///
    /// A wake-up carrying a prompt is a request for a turn in its session, so
    /// this runs one through the session processor - the same call the headless
    /// prompt path makes - after checking the binding it was computed for is
    /// still the binding (see [`App::handle_autofix_trigger`], whose rules the
    /// GUI path shares). Wake-ups are serialised per session, so two for one
    /// session run one after the other instead of as two concurrent turns, and
    /// the ones the watcher publishes while a turn is running wait for it.
    ///
    /// A notice-only wake-up (`ready`, `paused`, `closed`) carries no prompt.
    /// There is no window to draw it in headless, so it is logged and nothing
    /// else happens: it is still recorded, so it is not re-published.
    ///
    /// # Arguments
    ///
    /// * `processor` - the session processor that will run the turns; the agent
    ///   for each one is resolved from its cached configuration.
    #[must_use]
    pub fn spawn_consumer(self, processor: Arc<SessionProcessor>) -> HeadlessAutofixConsumer {
        let Self {
            storage,
            mut triggers,
            ..
        } = self;
        let pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let idle = Arc::new(tokio::sync::Notify::new());
        let started = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let turns: TurnGates = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let task = {
            let pending = Arc::clone(&pending);
            let idle = Arc::clone(&idle);
            let started = Arc::clone(&started);
            tokio::spawn(async move {
                loop {
                    match triggers.recv().await {
                        Ok(codemason_agent::event::Event::AutofixTrigger {
                            session_id,
                            kind,
                            prompt,
                            request,
                            ..
                        }) => {
                            if prompt.is_empty() {
                                tracing::info!(
                                    session_id = %session_id,
                                    kind = %kind,
                                    "autofix: notice recorded; headless has no window to show it in"
                                );
                                continue;
                            }
                            pending.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            tokio::spawn(run_headless_wakeup(
                                Arc::clone(&processor),
                                Arc::clone(&storage),
                                Arc::clone(&turns),
                                session_id,
                                prompt,
                                request,
                                Arc::clone(&pending),
                                Arc::clone(&idle),
                                Arc::clone(&started),
                            ));
                        }
                        Ok(_) => {}
                        // A lagged receiver lost wake-ups: the bus dropped them,
                        // not this consumer, and the watcher already recorded them
                        // as reported. Say so instead of claiming they ran.
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(dropped)) => {
                            tracing::warn!(
                                dropped,
                                "autofix: headless consumer fell behind and lost wake-ups"
                            );
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
        };
        HeadlessAutofixConsumer {
            pending,
            started,
            idle,
            task,
        }
    }
}

/// One headless turn, plus the bookkeeping [`HeadlessAutofixConsumer::drain`]
/// waits on.
///
/// A separate function rather than a closure so the per-session gate is one
/// object: the binding checks run *inside* it, so a wake-up for a session whose
/// binding changed while this one was queued is dropped rather than delivered
/// into the wrong request's turn.
#[allow(clippy::too_many_arguments)]
async fn run_headless_wakeup(
    processor: Arc<SessionProcessor>,
    storage: Arc<codemason_storage::Storage>,
    turns: TurnGates,
    session_id: String,
    prompt: String,
    request: RequestIdentity,
    pending: Arc<std::sync::atomic::AtomicUsize>,
    idle: Arc<tokio::sync::Notify>,
    started: Arc<std::sync::atomic::AtomicUsize>,
) {
    let gate = {
        let mut gates = turns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(gates.entry(session_id.clone()).or_default())
    };
    let turn_gate = gate.lock().await;
    if !autofix_is_on(&storage, &session_id) {
        tracing::info!(session_id = %session_id, "autofix: wake-up dropped; Auto-fix is off");
    } else if !bound_to_request(&storage, &session_id, &request) {
        tracing::info!(
            session_id = %session_id,
            "autofix: wake-up dropped; the session is bound to another request"
        );
    } else {
        started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let agent = headless_turn_agent(&processor);
        match processor
            .process_message(
                &session_id,
                &prompt,
                &agent,
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            )
            .await
        {
            Ok(_) => tracing::info!(session_id = %session_id, "autofix: wake-up ran a turn"),
            Err(e) => {
                tracing::warn!(error = %e, session_id = %session_id, "autofix: wake-up turn failed");
            }
        }
    }
    drop(turn_gate);
    if pending.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
        idle.notify_waiters();
    }
}

/// The agent a headless wake-up turn runs as: the configured default, with its
/// default model, falling back to the general agent exactly as the HTTP surface
/// does when resolution fails.
fn headless_turn_agent(processor: &SessionProcessor) -> Arc<AgentInfo> {
    let config = processor.load_config_cached();
    codemason_agent::agent::resolve_agent_with_model(
        &config.default_agent,
        &config,
        processor.provider_registry.as_ref(),
    )
    .unwrap_or_else(|e| {
        tracing::warn!(
            error = %e,
            "autofix: agent resolution failed; using the general agent"
        );
        Arc::new(AgentInfo::new("general", "General-purpose agent"))
    })
}

/// The handle [`HeadlessAutofix::spawn_consumer`] returns: what a one-shot front
/// end drains before it exits.
pub struct HeadlessAutofixConsumer {
    /// Wake-ups taken from the bus whose turn has not finished.
    pending: Arc<std::sync::atomic::AtomicUsize>,
    /// How many wake-ups got past the binding checks and started a turn.
    started: Arc<std::sync::atomic::AtomicUsize>,
    /// Signalled when `pending` reaches zero.
    idle: Arc<tokio::sync::Notify>,
    /// The task reading the bus.
    task: tokio::task::JoinHandle<()>,
}

impl HeadlessAutofixConsumer {
    /// How many wake-ups this consumer started a turn for.
    ///
    /// A wake-up dropped because Auto-fix was turned off, or because the session
    /// had been bound to another request since the poll, is not one: those are
    /// exactly the wake-ups that must not reach a turn, so counting them here
    /// would hide the distinction the checks exist to make.
    #[must_use]
    pub fn turns_started(&self) -> usize {
        self.started.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits until every wake-up this consumer has taken, or is about to take,
    /// has finished - or `timeout` passes.
    ///
    /// A front end that runs one turn and exits (`cdmn run`) must call this
    /// before it returns: a wake-up taken during that turn would otherwise stop
    /// halfway through and its item would never be acted on, while the watcher
    /// has already recorded it as reported.
    ///
    /// The count of taken wake-ups only rises once the consumer task has been
    /// scheduled and read the bus, so "nothing pending" on its own is not yet
    /// "nothing coming": a wake-up published a moment ago is still sitting in the
    /// bus. The wait therefore keeps listening for a short quiet window after the
    /// last wake-up settles, and returns only when nothing arrived in it.
    ///
    /// # Returns
    ///
    /// How many wake-ups were still unfinished when the wait ended; `0` means
    /// everything was delivered.
    pub async fn drain(&self, timeout: std::time::Duration) -> usize {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            // Register before reading the count, so a turn that finishes between
            // the two still wakes us.
            notified.as_mut().enable();
            let pending = self.pending.load(std::sync::atomic::Ordering::SeqCst);
            if pending == 0 {
                // Quiet window: give a wake-up published before the call but not
                // yet read off the bus its chance to be counted.
                match tokio::time::timeout_at(deadline, tokio::time::sleep(DRAIN_QUIET)).await {
                    Ok(()) => {}
                    Err(_elapsed) => {
                        return self.pending.load(std::sync::atomic::Ordering::SeqCst);
                    }
                }
                if self.pending.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                    return 0;
                }
                continue;
            }
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return self.pending.load(std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
}

/// How long [`HeadlessAutofixConsumer::drain`] keeps listening after the last
/// wake-up settles, so a wake-up published just before the drain is not mistaken
/// for no work at all.
const DRAIN_QUIET: std::time::Duration = std::time::Duration::from_millis(250);

impl Drop for HeadlessAutofixConsumer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// One gate per session: a wake-up holds it for the length of its turn.
type TurnGates =
    Arc<std::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>>;

/// Whether Auto-fix is still on and not paused for `session_id`.
///
/// A wake-up the watcher published before `/autofix off` or a pause landed is
/// stale: the user has just said not to act on it. An unreadable state counts as
/// off, so a broken database cannot start a turn. The GUI path asks the same
/// question through [`App::autofix_still_on`], which delegates here.
fn autofix_is_on(storage: &codemason_storage::Storage, session_id: &str) -> bool {
    match storage.session_autofix(session_id) {
        Ok(state) => state.is_some_and(|state| state.enabled && !state.paused),
        Err(e) => {
            tracing::warn!(error = %e, session_id, "autofix: state unreadable");
            false
        }
    }
}

/// Whether `session_id` is bound to `request` right now, through the same
/// top-level-session lookup the GUI path uses.
fn bound_to_request(
    storage: &codemason_storage::Storage,
    session_id: &str,
    request: &RequestIdentity,
) -> bool {
    let root = match storage.root_session_id(session_id) {
        Ok(root) => root,
        Err(e) => {
            tracing::warn!(error = %e, session_id, "autofix: binding unreadable");
            return false;
        }
    };
    match storage.session_request(&root) {
        Ok(Some(bound)) => {
            bound.forge == request.forge
                && bound.host == request.host
                && bound.repo == request.repo
                && bound.number == request.number
        }
        Ok(None) => false,
        Err(e) => {
            tracing::warn!(error = %e, session_id, "autofix: binding unreadable");
            false
        }
    }
}

impl App {
    /// Starts the Auto-fix watcher with the global `vcs.autofix` settings
    /// (spec SESSIONMENU D5). Called once at TUI startup; a second call does
    /// nothing.
    pub fn start_autofix_watcher(&mut self) {
        if self.autofix_wake.is_some() || tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let config = self
            .session_processor
            .load_config_cached()
            .vcs
            .autofix
            .clone();
        let counts = Arc::clone(&self.request_counts);
        let mut watcher = codemason_agent::autofix::AutofixWatcher::new(
            Arc::clone(&self.storage),
            Arc::clone(&self.event_bus),
            Arc::new(move |remote| counts.source_for(remote)),
            &config,
        )
        // A window takes the poll lease from `cdmn serve` or `cdmn run`, so the
        // wake-ups for the sessions it can open are published where it hears
        // them.
        .interactive();
        // spec `prreview` FR-012, NFR-002: the reviewer is the one `/review`
        // uses, so the command and the watcher together keep this process to one
        // review at a time. The switch is handed over with it: without a reviewer
        // no automatic review could start, and a review-enabled watcher would
        // hold the ready verdict (FR-033) with nothing able to release it. A
        // watcher started before the agent manager is running reviews nothing.
        if let Ok(reviewer) = self.review_engine() {
            let processor = Arc::clone(&self.session_processor);
            watcher = watcher
                .with_reviewer(reviewer)
                .with_review_enabled(move || processor.load_config_cached().vcs.review.enabled());
            // Recorded so **Merge it** holds a verdict only for a review the
            // running watcher can actually start (FR-033).
            self.autofix_reviewer_wired = true;
        }
        self.autofix_wake = Some(watcher.wake_handle());
        self.autofix_polling = Some(watcher.polling_handle());
        // Runs for the life of the process.
        drop(watcher.spawn());
    }

    /// Polls every watched request now instead of waiting for the watcher's
    /// next scheduled tick (the Auto-fix panel's **Check now**).
    ///
    /// The poll runs on the watcher's own task through the same wake handle
    /// `/autofix on` uses, so what it publishes and the heartbeat it stores
    /// are exactly what a scheduled poll produces: one code path, and no
    /// second set of forge credentials or attempt counting.
    ///
    /// A watcher is never woken while it is already scanning:
    /// `Notify::notify_one` stores a permit when nobody is parked, which the
    /// loop's next wait consumes at once - two full rounds of forge calls for
    /// one click. So a watcher that has not started yet is started (its loop
    /// runs `tick()` before it first waits) and not notified, a watcher whose
    /// tick is in progress is left to finish it, and only a parked watcher is
    /// notified.
    ///
    /// # Returns
    ///
    /// `true` when the scan was asked for; `false` when no watcher can run
    /// here (there is no async runtime), so the caller can say why nothing
    /// happened rather than reporting a scan that never ran.
    pub fn check_autofix_now(&mut self) -> bool {
        let Some(wake) = self.autofix_wake.as_ref() else {
            // None was running: the watcher this starts ticks before it first
            // waits, and a notify here would buy it a second scan at once.
            self.start_autofix_watcher();
            return self.autofix_wake.is_some();
        };
        if !self.autofix_scanning() {
            wake.notify_one();
        }
        true
    }

    /// Whether the watcher is in the middle of a poll right now.
    ///
    /// # Returns
    ///
    /// `true` while a scan runs, so the pane can say so and refuse a second
    /// one that would only be told about the first.
    #[must_use]
    pub fn autofix_scanning(&self) -> bool {
        self.autofix_polling
            .as_ref()
            .is_some_and(|polling| polling.load(std::sync::atomic::Ordering::SeqCst))
    }

    /// Writes one per-request Auto-fix setting with the bookkeeping every such
    /// write shares.
    ///
    /// # Arguments
    ///
    /// * `request` - the request the session is bound to, as read above.
    /// * `write` - the storage call, given the request's own session id (which a
    ///   forked session resolves to its root).
    ///
    /// # Errors
    //
    /// `NO_LONGER_BOUND` when the binding was removed (by another window or
    /// process) between the read and the write, so nothing was written (audit
    /// AF-03).
    fn write_bound_setting(
        &mut self,
        request: &SessionRequest,
        write: impl FnOnce(&str) -> anyhow::Result<bool>,
    ) -> Result<(), String> {
        if !write(&request.session_id).map_err(|e| e.to_string())? {
            return Err(NO_LONGER_BOUND.to_string());
        }
        self.sidebar.dirty = true;
        Ok(())
    }

    /// Wakes the watcher after a setting that makes it act is turned on, so a
    /// request that is already due is handled on the next poll rather than a
    /// period later.
    pub(crate) fn wake_autofix(&self) {
        if let Some(wake) = &self.autofix_wake {
            wake.notify_one();
        }
    }

    /// Turns Auto-fix on or off for the request session `id` is bound to.
    ///
    /// # Returns
    ///
    /// A one-line confirmation.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not bound or the write fails.
    pub(crate) fn set_session_autofix(&mut self, id: &str, on: bool) -> Result<String, String> {
        let request = self.session_request_of(id)?.ok_or(NOT_BOUND)?;
        let storage = Arc::clone(&self.storage);
        self.write_bound_setting(&request, |sid| storage.set_session_autofix(sid, on))?;
        // The panel's rows changed: re-read them now, as the Auto-merge toggle
        // does, instead of showing the old state until the periodic read.
        self.autofix_panel_read_at = None;
        self.autofix_status.remove(&request.session_id);
        if !on {
            return Ok(format!("Auto-fix off for {}.", label_of(&request)));
        }
        self.wake_autofix();
        let note = closed_note(&request.state, "watch");
        Ok(format!("Auto-fix on for {}.{note}", label_of(&request)))
    }

    /// Turns Auto-fix back on for the request session `id` is bound to (the
    /// Auto-fix panel card's *Resume Auto-fix*), as `/autofix on` does, and
    /// puts the outcome on the status line.
    pub fn resume_autofix(&mut self, id: &str) {
        self.status = match self.set_session_autofix(id, true) {
            Ok(message) => message,
            Err(message) => format!("autofix: {message}"),
        };
        self.sidebar.dirty = true;
    }

    /// Flips Auto-fix for the request session `id` is bound to (menu
    /// `Auto-fix: on/off`). A paused binding is turned back on, as
    /// `/autofix on` does: it is waiting on the user, and the menu row offers
    /// to resume it rather than to switch it off.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not bound or the write fails.
    pub(crate) fn toggle_session_autofix(&mut self, id: &str) -> Result<String, String> {
        let root = self
            .storage
            .root_session_id(id)
            .map_err(|e| e.to_string())?;
        let running = self
            .storage
            .session_autofix(&root)
            .map_err(|e| e.to_string())?
            .is_some_and(|state| state.enabled && !state.paused);
        self.set_session_autofix(id, !running)
    }

    /// Flips Auto-merge for the request session `id` is bound to (menu
    /// `Auto-merge: on/off`). Turning it on also turns Auto-fix on (the
    /// watcher's ready verdict is what it acts on) and wakes the watcher, so a
    /// request that is already ready is merged on the next poll.
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not bound or a write fails.
    pub(crate) fn toggle_session_automerge(&mut self, id: &str) -> Result<String, String> {
        let request = self.session_request_of(id)?.ok_or(NOT_BOUND)?;
        let on = !self
            .storage
            .session_autofix(&request.session_id)
            .map_err(|e| e.to_string())?
            .is_some_and(|state| state.automerge);
        self.set_session_automerge(id, on)
    }

    /// Turns Auto-merge on or off for the request session `id` is bound to
    /// (`/autofix merge on|off`); see [`App::toggle_session_automerge`].
    ///
    /// # Errors
    ///
    /// Returns a message when the session is not bound or a write fails.
    pub(crate) fn set_session_automerge(&mut self, id: &str, on: bool) -> Result<String, String> {
        let request = self.session_request_of(id)?.ok_or(NOT_BOUND)?;
        let storage = Arc::clone(&self.storage);
        self.write_bound_setting(&request, |sid| storage.set_session_automerge(sid, on))?;
        self.autofix_panel_read_at = None;
        if !on {
            return Ok(format!("Auto-merge off for {}.", label_of(&request)));
        }
        self.wake_autofix();
        let note = closed_note(&request.state, "merge");
        Ok(format!(
            "Auto-merge on for {}: it is merged once checks are green, it has no \
             conflicts and every review thread is resolved.{note}",
            label_of(&request)
        ))
    }

    /// Acts on one `Event::AutofixTrigger` (FR-18, FR-20, FR-22).
    ///
    /// A trigger with a prompt is sent to session `session_id` as a user
    /// message, or queued when that session is busy; a session that is not
    /// open is opened in the background first. A trigger without a prompt
    /// (`paused`, `closed`, and `ready` unless `vcs.autofix.wake_on_green` asks
    /// for the green wake-up) is shown as a notice. A background session
    /// is marked unread and the `on_notification` hook runs with kind
    /// `autofix`. What became of the trigger is an event of the session map.
    ///
    /// # Arguments
    ///
    /// * `session_id` - the bound session.
    /// * `kind` - `ci`, `conflict`, `review`, `paused`, `closed` or `ready`.
    /// * `summary` - the status line.
    /// * `prompt` - the message to send; empty for the notice-only kinds.
    /// * `request` - the request the watcher computed this for. The session's
    ///   binding can have changed since (a background bind, `/autofix bind`,
    ///   an unbind): a wake-up whose identity is no longer the binding is
    ///   dropped rather than delivered into a turn about another request.
    pub fn handle_autofix_trigger(
        &mut self,
        session_id: &str,
        kind: &str,
        summary: &str,
        prompt: &str,
        request: &RequestIdentity,
    ) {
        // A wake-up the watcher published before `/autofix off`, a pause or an
        // unbind landed is stale: the user has just said not to act on it.
        if !prompt.is_empty() && !self.autofix_still_on(session_id) {
            tracing::info!(
                session_id,
                kind,
                "autofix: trigger dropped; Auto-fix is off"
            );
            return;
        }
        // The binding itself can have been replaced between publish and
        // handle. Delivering then would put the previous request's CI failure,
        // reviewer text and branch into a turn about the new one.
        if !prompt.is_empty() && !self.autofix_binding_is(session_id, request) {
            tracing::info!(
                session_id,
                kind,
                "autofix: trigger dropped; the session is bound to another request"
            );
            return;
        }
        self.autofix_status
            .insert(session_id.to_string(), summary.to_string());
        self.sidebar.dirty = true;
        let key = (request.host.clone(), request.repo.clone(), request.number);
        let text = autofix_text(kind, summary);
        // What a wake-up comes to unless a branch below delivers it.
        let mut outcome = if prompt.is_empty() {
            Outcome::Notice
        } else {
            Outcome::NotDelivered
        };
        let focused = self.session.session_id.as_deref() == Some(session_id);
        if !focused && self.background.position(session_id).is_none() {
            if let Err(e) = self.open_in_background(session_id) {
                tracing::warn!(error = %e, session_id, "autofix: could not open session");
                self.note_event(session_id, Some(key), kind, text, outcome);
                return;
            }
        }
        let read = self.is_being_read(session_id);
        let on_screen = self.is_on_screen(session_id);
        self.with_open_session(session_id, |app| {
            if prompt.is_empty() {
                app.session.force_new_message = true;
                app.append_assistant_text(&format!("Auto-fix: {summary}"));
                app.session.force_new_message = true;
            } else if app.session.is_processing
                // A dispatched turn sets `cancel_flag` at once but
                // `is_processing` only on `MessageStart`; checking both makes
                // a second trigger in the same tick queue instead of starting
                // a concurrent turn. `MessageEnd` / `AgentError` clear both.
                || app.session.cancel_flag.is_some()
                || app.session.compact_in_progress
                || app.session.auto_compact_in_progress
                || app.session.pending_send_after_compact.is_some()
                // Only a prompt of the user continues a paused `/spec impl` run.
                || spec_is_paused(&app.session)
            {
                // The same cap the user's own submissions obey (spec
                // `inputqueue` FR-004/FR-015). Without it an unresponsive
                // session would collect wake-ups until the queue grew without
                // bound, and every one of them would later run as a turn.
                if app.session.input_queue.len() >= app.input_queue_capacity {
                    tracing::warn!(
                        session_id,
                        kind,
                        capacity = app.input_queue_capacity,
                        "autofix: input queue is full; dropping the wake-up"
                    );
                    app.autofix_status.insert(
                        session_id.to_string(),
                        format!("{summary} (not delivered: the input queue is full)"),
                    );
                } else {
                    app.session.input_queue.push_back(super::QueuedInput {
                        text: prompt.to_string(),
                        image_paths: Vec::new(),
                        origin: super::MessageOrigin::Autofix,
                    });
                    outcome = Outcome::Queued;
                }
            } else {
                // An Auto-fix message leaves the draft being typed alone.
                app.dispatch_message(
                    prompt.to_string(),
                    Vec::new(),
                    super::MessageOrigin::Autofix,
                );
                outcome = Outcome::Woken;
            }
            if !read {
                app.session.unread = true;
                if let Err(e) = app.storage.set_session_unread(session_id, true) {
                    tracing::warn!(error = %e, session_id, "could not mark session unread");
                }
                let directory = app.session.directory.clone();
                let config = app.session_processor.load_config_for(&directory);
                codemason_agent::hooks::fire_notification_hooks(
                    &config, &directory, session_id, "autofix", summary,
                );
            }
            if on_screen {
                app.status = summary.to_string();
            }
        });
        self.note_event(session_id, Some(key), kind, text, outcome);
        tracing::info!(session_id, kind, summary, "autofix trigger");
    }

    /// Whether session `session_id` is still bound with Auto-fix on and not
    /// paused. An unreadable state counts as off: a wake-up is never sent on
    /// a guess.
    ///
    /// The rule lives in [`autofix_is_on`], which the headless consumer asks
    /// too, so a wake-up is accepted and refused on the same grounds whichever
    /// front end is running.
    pub(crate) fn autofix_still_on(&self, session_id: &str) -> bool {
        autofix_is_on(&self.storage, session_id)
    }

    /// Whether session `session_id` is bound to `request` right now.
    ///
    /// The watcher computes a wake-up against a binding it read a moment ago,
    /// and a background bind, `/autofix bind` or an unbind can replace that
    /// binding before the handler runs. Delivering then would put the previous
    /// request's CI failure, reviewer text and branch into a turn about
    /// another request. An unreadable binding counts as "not this one", for
    /// the same reason [`App::autofix_still_on`] does.
    ///
    /// The comparison lives in [`bound_to_request`], shared with the headless
    /// consumer.
    pub(crate) fn autofix_binding_is(&self, session_id: &str, request: &RequestIdentity) -> bool {
        bound_to_request(&self.storage, session_id, request)
    }

    /// Opens stored session `session_id` in the background, leaving the
    /// focused session focused.
    fn open_in_background(&mut self, session_id: &str) -> Result<(), String> {
        let focused = self.session.session_id.clone();
        self.focus_session(session_id)?;
        match focused {
            Some(id) => self.focus_session(&id),
            None => Ok(()),
        }
    }
}

/// The Auto-fix part of `/autofix status`: on/off, paused, last poll, last
/// trigger, and attempts per kind at the last-seen head commit.
///
/// # Arguments
///
/// * `storage` - bindings, state and attempt counts.
/// * `request` - the session's binding.
/// * `state` - its Auto-fix state.
/// * `archived` - whether the bound session is archived. The watcher skips an
///   archived session's binding, so "Auto-fix: on" alone would describe a
///   request nothing polls.
fn autofix_lines(
    storage: &codemason_storage::Storage,
    request: &SessionRequest,
    state: &codemason_storage::AutofixState,
    archived: bool,
) -> String {
    let mode = AutofixMode::of(state.enabled, state.paused);
    let mode_text = match mode {
        AutofixMode::On => mode.word().to_string(),
        AutofixMode::Paused => format!(
            "{}, {} (/autofix on to resume)",
            mode.word(),
            codemason_types::autofix_text::WAITING_FACT
        ),
        AutofixMode::Off => format!("{} (/autofix on to turn it on)", mode.word()),
    };
    let mut lines = vec![format!("Auto-fix: {mode_text}")];
    if archived {
        lines.push(
            "Session archived: nothing is watched until it is restored (/session unarchive)"
                .to_string(),
        );
    }
    if let Some(at) = &state.last_polled_at {
        lines.push(format!("Last poll: {at}"));
    }
    if let Some(trigger) = &state.last_trigger {
        lines.push(format!("Last trigger: {trigger}"));
    }
    if let Some(sha) = &state.head_sha {
        let short = codemason_types::strutil::short_prefix(sha, 10);
        let counts: Vec<String> =
            codemason_agent::autofix::attempt_counts(storage, &request.session_id, sha)
                .into_iter()
                .map(|(kind, n)| match n {
                    Some(n) => format!("{kind} {n}"),
                    None => format!("{kind} ?"),
                })
                .collect();
        lines.push(format!("Attempts at {short}: {}", counts.join(", ")));
    }
    lines.join("\n")
}

/// The branch checked out in `dir`, or `None` outside a work tree, on a
/// detached head, or when git cannot be run.
pub(crate) fn current_branch(dir: &Path) -> Option<String> {
    codemason_tools_vcs::git::current_branch(dir)
        .map_err(|e| tracing::debug!(error = %e, "autofix: git unavailable for the branch"))
        .ok() // INTENTIONAL: no branch is shown when git cannot be run; logged above.
        .flatten()
}

impl App {
    /// Show or hide the Auto-fix panel.
    ///
    /// Showing it starts a fresh read of the watched requests and the
    /// watcher's state ([`App::refresh_autofix_panel`]), so the pane draws the
    /// read before it rather than waiting for the next tick; the fresh one
    /// lands a pass later. Hiding it drops a text selection or context menu in
    /// it.
    ///
    /// # Arguments
    ///
    /// * `shown` - whether the Auto-fix panel is shown.
    pub fn set_autofix_panel_shown(&mut self, shown: bool) {
        self.show_autofix_panel = shown;
        if shown {
            // It sits over the side panels like the Context tab, but not
            // over the Context tab itself; see `dismiss_pinned_panels`.
            if self.show_context_panel {
                self.set_context_panel_shown(false);
            }
            self.autofix_panel_read_at = None;
            self.refresh_autofix_panel();
        }
    }

    /// Apply the Auto-fix panel read a worker has finished, and start the next
    /// one.
    ///
    /// Nothing here reads the database. The bindings, each request's wake-ups,
    /// the watcher heartbeat and the attempt counts are queries on the
    /// connection the watcher and every other window write through, so a
    /// contended write parks the reader for as long as the storage busy timeout
    /// (30 s): running them on the draw thread is a frozen window. A worker
    /// thread reads them ([`crate::autofix_panel::read_panel`]) and leaves the
    /// result in [`App::autofix_panel_read`]; this pass moves a finished read
    /// into [`App::autofix_panel`] and starts the next one once every
    /// [`AUTOFIX_PANEL_REFRESH`] while the panel is shown or has a window of its
    /// own, and every [`AUTOFIX_STATUS_REFRESH`] while it is hidden. Called from the
    /// housekeeping pass, one read at a time.
    ///
    /// It runs whether or not the panel is shown: the status bar reads the
    /// same view for the focused session ([`App::autofix_status_line`]), and a
    /// session with Auto-fix on but nothing pending is exactly the case that
    /// has no wake-up to report.
    pub fn refresh_autofix_panel(&mut self) {
        self.apply_autofix_panel_read();
        let interval = if self.autofix_panel_open() {
            AUTOFIX_PANEL_REFRESH
        } else {
            AUTOFIX_STATUS_REFRESH
        };
        let due = self
            .autofix_panel_read_at
            .is_none_or(|at| at.elapsed() >= interval);
        // One read at a time: a second would only race the first into the slot,
        // and the state it describes is already on its way.
        if !due || self.autofix_panel_reading() {
            return;
        }
        self.autofix_panel_read_at = Some(std::time::Instant::now());
        let storage = Arc::clone(&self.storage);
        let watcher = self.autofix_panel.watcher.clone();
        let slot = Arc::clone(&self.autofix_panel_read);
        // A plain thread, not `spawn_blocking`: the read can sit for the whole
        // storage busy timeout, and a pane that redraws every two seconds has no
        // business holding a tokio worker for that; nor does it need a runtime
        // to exist, so a headless `App` without one still fills its pane.
        std::thread::spawn(move || {
            let read = crate::autofix_panel::read_panel(&storage, watcher);
            *slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(read);
        });
    }

    /// Whether the panel's rows are being read off the draw thread, or a
    /// finished read has landed and the pass has not applied it yet.
    ///
    /// `true` from the moment [`App::refresh_autofix_panel`] hands the read to
    /// its worker until [`App::refresh_autofix_panel`] applies the result.
    #[must_use]
    pub fn autofix_panel_reading(&self) -> bool {
        Arc::strong_count(&self.autofix_panel_read) > 1
            || self
                .autofix_panel_read
                .lock()
                .map_or(true, |slot| slot.is_some())
    }

    /// Move a finished panel read into place, if one has landed.
    ///
    /// A failed bindings read keeps the watcher section the panel already had
    /// (the heartbeat is a different read, which may well have succeeded) and
    /// clears the rows: the rows from the read before it can no longer be shown
    /// as current, and a pane that drew them anyway would say the watcher is
    /// watching requests it may no longer be watching.
    fn apply_autofix_panel_read(&mut self) {
        let landed = {
            let mut slot = self
                .autofix_panel_read
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            slot.take()
        };
        let Some(read) = landed else {
            return;
        };
        if let Some(bindings) = &read.bindings {
            // A summary describes the moment a wake-up fired, so it is dropped
            // once the fact behind it is no longer true; this is the one place
            // that sees every binding, so it is where that is noticed.
            self.forget_spent_autofix_summaries(bindings);
        }
        // A poll stores what it read without an event of its own, so this is
        // where the sidebar's cached copy learns that there is news.
        if read.view.watcher.last_poll_at != self.autofix_panel.watcher.last_poll_at {
            self.sidebar.dirty = true;
        }
        self.autofix_panel = read.view;
    }

    /// Drop the status bar's Auto-fix summaries whose fact has stopped being
    /// true.
    ///
    /// A summary is written when a wake-up fires and describes that moment:
    /// `CI failed: 3 attempts`, `PR #67 ready to merge`. Turning Auto-fix off,
    /// binding and unbinding clear it themselves, because each of those is a
    /// key the reader presses; a request that is merged or closed, or a session
    /// that is archived, happens without anyone pressing anything here, and the
    /// bar used to go on reporting it until the session was rebound. The
    /// bindings the panel has just read are exactly the fact to test a summary
    /// against, so this runs on that read and not on a poll of its own.
    ///
    /// A paused binding keeps its summary: pausing happens *because* of the
    /// wake-up, so that summary is the newest true thing about the request.
    ///
    /// # Arguments
    ///
    /// * `bindings` - every binding, as the panel just read them.
    fn forget_spent_autofix_summaries(&mut self, bindings: &[codemason_storage::AutofixBinding]) {
        if self.autofix_status.is_empty() {
            return;
        }
        let live: std::collections::HashSet<&str> = bindings
            .iter()
            .filter(|binding| {
                binding.state.enabled && binding.request.state == "open" && !binding.archived
            })
            .map(|binding| binding.request.session_id.as_str())
            .collect();
        self.autofix_status
            .retain(|session_id, _| live.contains(session_id.as_str()));
    }

    /// The Auto-fix line the status bar shows for the focused session.
    ///
    /// The last wake-up's own summary wins when there is one: it names what
    /// happened and when, which no count can. It is skipped when it merely
    /// repeats the bar's own status text, so the bar never says the same thing
    /// twice. With nothing pending, the session's bindings still speak
    /// ([`AutofixPanelView::session_summary`]), so Auto-fix switched on and
    /// quiet is visible instead of silent.
    ///
    /// # Returns
    ///
    /// e.g. `CI failed: 3 attempts`, `Auto-fix: 2 watched`; `None` when no
    /// session is focused or it has nothing bound.
    ///
    /// [`AutofixPanelView::session_summary`]:
    /// crate::autofix_panel::AutofixPanelView::session_summary
    pub fn autofix_status_line(&self) -> Option<String> {
        let id = self.session.session_id.as_deref()?;
        if let Some(summary) = self
            .autofix_status
            .get(id)
            .filter(|summary| **summary != self.status)
        {
            return Some(summary.clone());
        }
        self.autofix_panel.session_summary(id)
    }
}
