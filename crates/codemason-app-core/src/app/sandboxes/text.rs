//! The text forms of `/sandboxes`: `list`, `stop`, `delete`, `cleanup` and
//! `help`. They cover every configured host at once.
//!
//! What a host sent is escaped, because the answer is rendered as Markdown.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;

use chrono::Utc;
use codemason_types::mdtable;
use futures::future::join_all;

use super::jobs::{Access, Configured, Outcome};
use super::{
    SANDBOX_DELETE_WARNING, SANDBOX_OTHER_PROCESSES, SandboxAction, SandboxPanelRow, clean, short,
    unreadable_text,
};

/// The shortest prefix of a session id that is accepted.
const MIN_PREFIX: usize = 6;

/// What `/sandboxes` was asked to do.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command {
    /// Open the panel.
    Open,
    Help,
    List,
    Stop {
        session: String,
    },
    /// Without `yes` it only says what it would delete.
    Delete {
        session: String,
        yes: bool,
    },
    /// Delete the sandboxes of archived and deleted sessions.
    Cleanup {
        yes: bool,
    },
}

/// The answer and the status line that goes with it.
type Reply = (String, String);

/// A sandbox and the place it is in.
type Placed = (String, SandboxPanelRow);

/// What the last preview of each kind offered to delete and is still there. The
/// key is the session of a `delete`, or the start of it as it was typed when it was
/// not found, and `None` for `cleanup`.
pub(super) type Previews = HashMap<Option<String>, Vec<Placed>>;

/// Whether two keys of [`Previews`] can mean the same.
fn related(one: &Option<String>, other: &Option<String>) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => one.starts_with(other) || other.starts_with(one),
        (None, Some(_)) | (Some(_), None) => false,
    }
}

/// Keeps `offer` as the newest preview of `key`.
fn keep(previews: &mut Previews, key: Option<String>, offer: Vec<Placed>) {
    previews.retain(|known, _| !related(known, &key));
    previews.insert(key, offer);
}

/// One host in an answer.
struct Site {
    /// Where it is, as [`HostSource::place`] says.
    ///
    /// [`HostSource::place`]: codemason_agent::backend::hosted::janitor::HostSource::place
    place: String,
    /// Its first entry in [`Configured::backends`].
    index: usize,
    /// The ids of the entries that name it.
    names: String,
    target: String,
    rows: Result<Vec<SandboxPanelRow>, String>,
    /// The names of the sandboxes there that cannot be read.
    unreadable: BTreeSet<String>,
}

impl Site {
    fn ours(&self) -> impl Iterator<Item = &SandboxPanelRow> {
        let rows = self.rows.iter().flatten();
        rows.filter(|row| !row.is_other())
    }

    /// [`Self::ours`], each with this place.
    fn placed(&self) -> impl Iterator<Item = Placed> {
        let ours = self.ours();
        ours.map(|row| (self.place.clone(), row.clone()))
    }
}

impl Command {
    /// Reads the words after `/sandboxes`.
    ///
    /// # Errors
    ///
    /// Returns what is wrong with them.
    pub(super) fn parse(args: &str) -> Result<Self, String> {
        let mut words: Vec<_> = args.split_whitespace().collect();
        let count = words.len();
        words.retain(|word| *word != "--yes");
        let yes = words.len() < count;
        let command = match words.as_slice() {
            [] => Self::Open,
            ["help" | "--help" | "-h"] => Self::Help,
            ["list"] => Self::List,
            ["stop", session] => Self::Stop {
                session: (*session).to_string(),
            },
            ["delete", session] => Self::Delete {
                session: (*session).to_string(),
                yes,
            },
            ["cleanup"] => Self::Cleanup { yes },
            ["stop" | "delete"] => {
                return Err("Name a session. `/sandboxes list` shows them.".into());
            }
            _ => return Err("That is no form of `/sandboxes`. See `/sandboxes help`.".into()),
        };
        match command {
            Self::Delete { .. } | Self::Cleanup { .. } => Ok(command),
            Self::Open | Self::Help | Self::List | Self::Stop { .. } if yes => {
                Err("`--yes` goes only with `delete` and `cleanup`.".into())
            }
            Self::Open | Self::Help | Self::List | Self::Stop { .. } => Ok(command),
        }
    }

    /// Does it and says how it went.
    ///
    /// After a preview, a `--yes` deletes at most what `previews` say that it
    /// offered, until all of that is gone.
    pub(super) async fn run(self, access: &Access, previews: &mut Previews) -> Reply {
        let configured = match access.configured().await {
            Ok(configured) => configured,
            Err(reason) => {
                // A preview that named nothing leaves nothing to a `--yes`.
                match self {
                    Self::Delete {
                        session,
                        yes: false,
                    } => keep(previews, Some(session), Vec::new()),
                    Self::Cleanup { yes: false } => keep(previews, None, Vec::new()),
                    Self::Delete { yes: true, .. }
                    | Self::Cleanup { yes: true }
                    | Self::Open
                    | Self::Help
                    | Self::List
                    | Self::Stop { .. } => {}
                }
                let text = format!("From: /sandboxes\n\n[warn] {}", reason);
                return (text, crate::status_text::sandboxes("not available"));
            }
        };
        let sites = sites(access, &configured).await;
        match self {
            Self::Open | Self::Help => (help(), crate::status_text::sandboxes("help")),
            Self::List => list(&sites),
            Self::Stop { session } => {
                let chosen = match resolve(&session, &sites) {
                    Ok(chosen) => chosen,
                    Err(problem) => return refusal("stop", &problem, &sites),
                };
                let action = SandboxAction::Stop;
                change(access, &configured, &sites, action, "stop", chosen, None)
                    .await
                    .0
            }
            Self::Delete { session, yes } => {
                let chosen = match resolve(&session, &sites) {
                    Ok(chosen) => chosen,
                    Err(problem) => {
                        if !yes {
                            // It named nothing, so a `--yes` after it has nothing.
                            keep(previews, Some(session), Vec::new());
                        } else if let Some(key) = open_offer(previews, &session, &sites) {
                            // Say what became of what the preview offered.
                            let command = format!("delete {}", clean(&session).replace('`', ""));
                            let none = Vec::new();
                            return delete(
                                access,
                                &configured,
                                &sites,
                                previews,
                                Some(key),
                                &command,
                                none,
                            )
                            .await;
                        }
                        return refusal("delete", &problem, &sites);
                    }
                };
                let id = chosen.first().map(|(_, row)| &row.row.sandbox.session_id);
                let id = id.cloned().unwrap_or_default();
                let command = format!("delete {}", clean(&id).replace('`', ""));
                if !yes {
                    keep(previews, Some(id), offered(&chosen));
                    return preview("delete", &command, &chosen, &sites);
                }
                let key = Some(id);
                delete(access, &configured, &sites, previews, key, &command, chosen).await
            }
            Self::Cleanup { yes } => {
                let chosen: Vec<_> = sites
                    .iter()
                    .flat_map(Site::placed)
                    .filter(|(_, row)| row.is_unused())
                    .collect();
                if !yes {
                    keep(previews, None, offered(&chosen));
                }
                // With an open offer, say what became of it.
                let open = yes && previews.get(&None).is_some_and(|offer| !offer.is_empty());
                if chosen.is_empty() && !open {
                    let problem = "No sandbox of an archived or deleted session was found.";
                    return refusal("cleanup", problem, &sites);
                }
                if !yes {
                    return preview("cleanup", "cleanup", &chosen, &sites);
                }
                delete(
                    access,
                    &configured,
                    &sites,
                    previews,
                    None,
                    "cleanup",
                    chosen,
                )
                .await
            }
        }
    }
}

/// The key of the preview that still offers something of `session`, an id or the
/// start of one, although no sandbox of it is listed. `None` when several do.
fn open_offer(previews: &Previews, session: &str, sites: &[Site]) -> Option<String> {
    let mut ours = sites.iter().flat_map(Site::ours);
    if session.chars().count() < MIN_PREFIX
        || ours.any(|row| row.row.sandbox.session_id.starts_with(session))
    {
        return None;
    }
    let typed = Some(session.to_string());
    let mut open = previews
        .iter()
        .filter(|(key, offer)| related(key, &typed) && !offer.is_empty());
    match (open.next(), open.next()) {
        (Some((key, _)), None) => key.clone(),
        (Some(_), Some(_)) | (None, _) => None,
    }
}

/// Those of `chosen` that a preview offers to delete.
fn offered(chosen: &[Placed]) -> Vec<Placed> {
    let free = chosen.iter().filter(|(_, row)| row.blocked().is_none());
    free.cloned().collect()
}

/// Carries out `command` with `--yes`: deletes what the preview of `key` offered, or
/// `chosen` when there was none.
///
/// The offer is passed on as it was shown, so that [`Access::change`] finds whatever
/// has changed since. What it did not delete stays offered.
async fn delete(
    access: &Access,
    configured: &Configured,
    sites: &[Site],
    previews: &mut Previews,
    key: Option<String>,
    command: &str,
    chosen: Vec<Placed>,
) -> Reply {
    let form = command.split(' ').next().unwrap_or(command);
    let action = SandboxAction::Delete;
    let known = previews.iter().find(|(known, _)| related(known, &key));
    let Some(shown) = known.map(|(_, offer)| offer.clone()) else {
        let done = change(access, configured, sites, action, form, chosen, None);
        return done.await.0;
    };
    let is_new = |(place, row): &Placed| {
        !shown.iter().any(|(seen_in, seen)| {
            seen_in == place && seen.row.sandbox.name == row.row.sandbox.name
        })
    };
    let new = chosen.into_iter().filter(is_new).collect();
    let new = Some((command, new));
    // Until this has ended the whole offer stands, also if it panics.
    let (reply, rest) = change(access, configured, sites, action, form, shown, new).await;
    if rest.is_empty() {
        previews.retain(|known, _| !related(known, &key));
    } else {
        keep(previews, key, rest);
    }
    reply
}

/// Lists every host once, all at the same time. Two entries can name one host.
async fn sites(access: &Access, configured: &Configured) -> Vec<Site> {
    let hosts = std::sync::Arc::clone(&access.hosts);
    let descriptors: Vec<_> = configured
        .backends
        .iter()
        .map(|backend| backend.descriptor.clone())
        .collect();
    let count = descriptors.len();
    // Reads the files that name the hosts.
    let places = tokio::task::spawn_blocking(move || {
        let descriptors = descriptors.iter().enumerate();
        descriptors
            .map(|(index, descriptor)| match hosts.place(descriptor) {
                Some(Ok(place)) => place,
                // Listing it says what is wrong.
                Some(Err(_)) | None => format!("entry {index}"),
            })
            .collect::<Vec<_>>()
    })
    .await;
    let places = places.unwrap_or_else(|error| {
        tracing::warn!(%error, "cannot tell which backends share a host");
        (0..count).map(|index| format!("entry {index}")).collect()
    });
    let ids = configured.ids();
    let mut entries = BTreeMap::<String, Vec<usize>>::new();
    for (index, place) in places.into_iter().enumerate() {
        entries.entry(place).or_default().push(index);
    }
    let mut sites = join_all(entries.into_iter().map(async |(place, entries)| {
        let index = entries[0];
        let names: Vec<_> = entries.iter().map(|at| ids[*at].clone()).collect();
        let (place, target, rows, unreadable) = match access.list(configured, index).await {
            Ok(listing) => (
                listing.place,
                listing.target,
                Ok(listing.rows),
                listing.unreadable,
            ),
            Err(reason) => (place, String::new(), Err(reason), BTreeSet::new()),
        };
        Site {
            place,
            index,
            names: names.join(", "),
            target,
            rows,
            unreadable,
        }
    }))
    .await;
    sites.sort_by_key(|site| site.index);
    sites
}

/// The sandboxes of the session that `wanted` names, by its id or the start of
/// it.
///
/// # Errors
///
/// Returns why it names no session, or none for certain.
fn resolve(wanted: &str, sites: &[Site]) -> Result<Vec<Placed>, String> {
    let of = |matches: &dyn Fn(&str) -> bool| -> Vec<Placed> {
        sites
            .iter()
            .flat_map(Site::placed)
            .filter(|(_, row)| matches(&row.row.sandbox.session_id))
            .collect()
    };
    let exact = of(&|id| id == wanted);
    if !exact.is_empty() {
        return Ok(exact);
    }
    if wanted.chars().count() < MIN_PREFIX {
        return Err(format!(
            "Give the session's id or at least the first {MIN_PREFIX} characters of it."
        ));
    }
    let found = of(&|id| id.starts_with(wanted));
    let sessions: BTreeSet<_> = found
        .iter()
        .map(|(_, r)| &r.row.sandbox.session_id)
        .collect();
    let shown = md(wanted);
    match sessions.len() {
        0 => Err(format!(
            "No sandbox of this installation belongs to a session `{}`.",
            clean(wanted).replace('`', "")
        )),
        1 if sites.iter().any(|site| site.rows.is_err()) => Err(format!(
            "Not every backend could be listed, so {shown} may not be the only session that \
             starts so. Give the whole id:\n\n{}",
            candidates(&found)
        )),
        1 => Ok(found),
        _ => Err(format!(
            "More than one session starts with {shown}. Nothing was changed. Give more of the \
             id:\n\n{}",
            candidates(&found)
        )),
    }
}

/// One line for each of `rows`, with the whole id.
fn candidates(rows: &[Placed]) -> String {
    let lines: BTreeSet<_> = rows
        .iter()
        .map(|(_, row)| format!("- {} {}\n", md(&row.row.sandbox.session_id), md(&row.title)))
        .collect();
    lines.into_iter().collect()
}

fn list(sites: &[Site]) -> Reply {
    let now = Utc::now();
    let ids: BTreeSet<_> = sites
        .iter()
        .flat_map(Site::ours)
        .map(|row| row.row.sandbox.session_id.as_str())
        .collect();
    let mut text = "From: /sandboxes list\n".to_string();
    let mut count = 0;
    for site in sites {
        let Ok(rows) = &site.rows else {
            continue;
        };
        let _ = write!(text, "\n### {} ({})\n\n", md(&site.names), md(&site.target)); // INTENTIONAL: writing to a String cannot fail
        let ours: Vec<_> = site.ours().collect();
        count += ours.len();
        if ours.is_empty() {
            text.push_str("No sandboxes here.\n");
        } else {
            let head = ["Session", "Id", "State", "Use", "Age", "Workspace", "Note"];
            let cells = ours.iter().map(|row| {
                vec![
                    md(&row.title),
                    md(&short(&row.row.sandbox.session_id, &ids)),
                    md(&row.state_text()),
                    row.use_text().to_string(),
                    row.age_text(now),
                    md(&row.workspace_text()),
                    row.note(now).unwrap_or_default(),
                ]
            });
            text.push_str(&mdtable::table(&head, cells));
        }
        let others = rows.len() - ours.len();
        if others > 0 {
            let _ = write!(text, "\nOther installations have {others} here.\n"); // INTENTIONAL: writing to a String cannot fail
        }
    }
    text.push_str(&unlisted(sites));
    (
        text,
        crate::status_text::sandboxes(format!("{count} listed")),
    )
}

/// What would be deleted by `command` with `--yes`.
fn preview(form: &str, command: &str, chosen: &[Placed], sites: &[Site]) -> Reply {
    let mut text = format!("From: /sandboxes {form}\n\n");
    let (blocked, free): (Vec<_>, Vec<_>) =
        chosen.iter().partition(|(_, row)| row.blocked().is_some());
    if free.is_empty() {
        text.push_str("Nothing can be deleted at the moment.\n");
    } else {
        text.push_str("This would delete the containers and workspaces of:\n\n");
        for (_, row) in &free {
            let _ = writeln!(text, "- {}", describe(row)); // INTENTIONAL: writing to a String cannot fail
        }
        let _ = write!(
            text,
            "\n{SANDBOX_DELETE_WARNING} {SANDBOX_OTHER_PROCESSES}\n\nNothing was deleted. To do \
             it, run `/sandboxes {command} --yes`.\n"
        ); // INTENTIONAL: writing to a String cannot fail
    }
    if !blocked.is_empty() {
        text.push_str("\nThese would be left alone:\n\n");
        for (_, row) in &blocked {
            let why = row.blocked().unwrap_or_default();
            let _ = writeln!(text, "- {}: {why}", describe(row)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    text.push_str(&unlisted(sites));
    (text, crate::status_text::sandboxes("nothing deleted"))
}

fn describe(row: &SandboxPanelRow) -> String {
    let id = md(&row.row.sandbox.session_id);
    format!("{} ({}, {id})", md(&row.title), row.use_text())
}

/// Does `action` to `chosen` and says what was done and what was not. Also returns
/// those of `chosen` that are still there.
///
/// After a preview, `new` are the sandboxes that it did not offer, with the command
/// that would show them.
async fn change(
    access: &Access,
    configured: &Configured,
    sites: &[Site],
    action: SandboxAction,
    form: &str,
    chosen: Vec<Placed>,
    new: Option<(&str, Vec<Placed>)>,
) -> (Reply, Vec<Placed>) {
    let mut rest = chosen.clone();
    let mut by_place = BTreeMap::<String, Vec<SandboxPanelRow>>::new();
    for (place, row) in chosen {
        by_place.entry(place).or_default().push(row);
    }
    let mut all = Outcome::default();
    let mut changes = Vec::new();
    for (place, rows) in by_place {
        // A preview can name a place that is gone from the config by now.
        match sites.iter().find(|site| site.place == place) {
            Some(site) => changes.push(async move {
                let index = site.index;
                let outcome = access.change(configured, index, &place, action, rows).await;
                (place, outcome)
            }),
            None => all.leave(&rows, "no backend leads to its place any more"),
        }
    }
    for (place, outcome) in join_all(changes).await {
        rest.retain(|(at, row)| *at != place || !outcome.over.contains(&row.row.sandbox.name));
        all.done.extend(outcome.done);
        all.in_part.extend(outcome.in_part);
        all.unclear.extend(outcome.unclear);
        all.left.extend(outcome.left);
    }
    let past = action.past();
    let mut text = format!("From: /sandboxes {form}\n");
    let mut status = crate::status_text::sandboxes(format!("{} {past}", all.done.len()));
    if !all.done.is_empty() {
        let _ = write!(text, "\n[ok] These were {past}:\n\n"); // INTENTIONAL: writing to a String cannot fail
        for name in &all.done {
            let _ = writeln!(text, "- {}", md(name)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    for problem in all.problems(action) {
        let _ = write!(status, ", {} {}", problem.which.len(), problem.what); // INTENTIONAL: writing to a String cannot fail
        let end = match problem.meaning {
            "" => ":".to_string(),
            meaning => format!(". {meaning}"),
        };
        let _ = write!(text, "\n[warn] These were {}{end}\n\n", problem.what); // INTENTIONAL: writing to a String cannot fail
        for (name, why) in problem.which {
            let _ = writeln!(text, "- {}: {}", md(name), md(why)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    if let Some((command, _)) = new.as_ref().filter(|_| !rest.is_empty()) {
        let _ = write!(
            text,
            "\nThe preview still offers what was not deleted, as it was then. Run `/sandboxes \
             {command}` for a new one.\n"
        ); // INTENTIONAL: writing to a String cannot fail
    }
    if let Some((command, new)) = new.filter(|(_, new)| !new.is_empty()) {
        let _ = write!(
            text,
            "\n[warn] The preview did not offer these, so they were left alone. Run `/sandboxes \
             {command}` again to see what it would delete now.\n\n"
        ); // INTENTIONAL: writing to a String cannot fail
        for (_, row) in &new {
            let _ = writeln!(text, "- {}", describe(row)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    if action == SandboxAction::Stop {
        let _ = write!(text, "\n{SANDBOX_OTHER_PROCESSES}\n"); // INTENTIONAL: writing to a String cannot fail
    }
    text.push_str(&unlisted(sites));
    ((text, status), rest)
}

fn refusal(form: &str, problem: &str, sites: &[Site]) -> Reply {
    let text = format!("From: /sandboxes {form}\n\n[warn] {problem}\n");
    (
        text + &unlisted(sites),
        crate::status_text::sandboxes("nothing done"),
    )
}

/// The backends that could not be listed, and why, and the sandboxes that could not
/// be read.
fn unlisted(sites: &[Site]) -> String {
    let problems = sites.iter().filter_map(|site| {
        let name = md(&site.names);
        match &site.rows {
            Err(reason) => Some(format!(
                "\n[warn] {name} could not be listed: {}\n",
                md(reason)
            )),
            Ok(_) => {
                let text = unreadable_text(&site.unreadable)?;
                Some(format!("\n[warn] {name}: {}\n", md(&text)))
            }
        }
    });
    problems.collect()
}

/// `text` from elsewhere for use in Markdown: cleaned and shown as it is.
fn md(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in clean(text).chars() {
        // `|` is escaped where a table is built.
        if matches!(
            c,
            '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '~' | '&' | '!'
        ) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// `/sandboxes help`.
pub(super) fn help() -> String {
    format!(
        "From: /sandboxes help\n\n\
         ## /sandboxes - sandboxes on other systems\n\n\
         A session whose backend runs on another system has a sandbox there: a container and \
         a workspace with its files. They are cleaned up by themselves after the session was \
         deleted.\n\n\
         | Form | Description |\n\
         |---|---|\n\
         | `/sandboxes` | Open the Sandboxes dialog |\n\
         | `/sandboxes list` | List the sandboxes of every configured backend |\n\
         | `/sandboxes stop <session>` | End the container and keep the workspace |\n\
         | `/sandboxes delete <session> [--yes]` | Delete the container and the workspace |\n\
         | `/sandboxes cleanup [--yes]` | Delete the sandboxes of all archived and deleted sessions, files included |\n\
         | `/sandboxes help` | Show this help |\n\n\
         `<session>` is a session's id, or at least the first {MIN_PREFIX} characters of it. \
         Without `--yes`, `delete` and `cleanup` only say what they would delete. After \
         that, `--yes` deletes no more than what was named, also when it is repeated because \
         something failed, until all of that is gone. A `--yes` without such a preview deletes \
         everything that the form covers at that moment. {SANDBOX_DELETE_WARNING}\n\n\
         A sandbox in use is left alone. This codemason only knows of the turns that run in it, \
         not of those in another one."
    )
}
