//! The text forms of `/sandboxes`: `list`, `stop`, `delete`, `cleanup` and
//! `help`. They cover every configured host at once.
//!
//! What a host sent is escaped, because the answer is rendered as Markdown.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use chrono::Utc;
use codemason_types::mdtable;
use futures::future::join_all;

use super::jobs::{Access, Configured, Outcome};
use super::{SANDBOX_DELETE_WARNING, SandboxAction, SandboxPanelRow, clean};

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

/// One host in an answer.
struct Site {
    /// Its first entry in [`Configured::backends`].
    index: usize,
    /// The ids of the entries that name it.
    names: String,
    target: String,
    rows: Result<Vec<SandboxPanelRow>, String>,
}

impl Site {
    fn ours(&self) -> impl Iterator<Item = &SandboxPanelRow> {
        let rows = self.rows.iter().flatten();
        rows.filter(|row| !row.is_other())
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
    pub(super) async fn run(self, access: &Access) -> Reply {
        let configured = match access.configured().await {
            Ok(configured) => configured,
            Err(reason) => {
                let text = format!("From: /sandboxes\n\n[warn] {}", reason);
                return (text, "sandboxes: not available".to_string());
            }
        };
        let sites = sites(access, &configured).await;
        match self {
            Self::Open | Self::Help => (help(), "sandboxes: help".to_string()),
            Self::List => list(&sites),
            Self::Stop { session } => {
                let chosen = match resolve(&session, &sites) {
                    Ok(chosen) => chosen,
                    Err(problem) => return refusal("stop", &problem, &sites),
                };
                let action = SandboxAction::Stop;
                change(access, &configured, &sites, action, "stop", chosen).await
            }
            Self::Delete { session, yes } => {
                let chosen = match resolve(&session, &sites) {
                    Ok(chosen) => chosen,
                    Err(problem) => return refusal("delete", &problem, &sites),
                };
                if !yes {
                    let id = chosen.first().map(|(_, row)| &row.row.sandbox.session_id);
                    let id = id.map(|id| clean(id).replace('`', "")).unwrap_or_default();
                    return preview("delete", &format!("delete {id}"), &chosen, &sites);
                }
                let action = SandboxAction::Delete;
                change(access, &configured, &sites, action, "delete", chosen).await
            }
            Self::Cleanup { yes } => {
                let chosen: Vec<_> = sites
                    .iter()
                    .flat_map(|site| site.ours().map(move |row| (site.index, row.clone())))
                    .filter(|(_, row)| row.is_unused())
                    .collect();
                if chosen.is_empty() {
                    let problem = "No sandbox of an archived or deleted session was found.";
                    return refusal("cleanup", problem, &sites);
                }
                if !yes {
                    return preview("cleanup", "cleanup", &chosen, &sites);
                }
                let action = SandboxAction::Delete;
                change(access, &configured, &sites, action, "cleanup", chosen).await
            }
        }
    }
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
    let mut sites = join_all(entries.into_values().map(async |entries| {
        let index = entries[0];
        let names: Vec<_> = entries.iter().map(|at| ids[*at].clone()).collect();
        let (target, rows) = match access.list(configured, index).await {
            Ok(listing) => (listing.target, Ok(listing.rows)),
            Err(reason) => (String::new(), Err(reason)),
        };
        Site {
            index,
            names: names.join(", "),
            target,
            rows,
        }
    }))
    .await;
    sites.sort_by_key(|site| site.index);
    sites
}

/// The sandboxes of the session that `wanted` names, by its id or the start of
/// it, with the index of their backend.
///
/// # Errors
///
/// Returns why it names no session, or none for certain.
fn resolve(wanted: &str, sites: &[Site]) -> Result<Vec<(usize, SandboxPanelRow)>, String> {
    let of = |matches: &dyn Fn(&str) -> bool| -> Vec<(usize, SandboxPanelRow)> {
        sites
            .iter()
            .flat_map(|site| site.ours().map(move |row| (site.index, row.clone())))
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
fn candidates(rows: &[(usize, SandboxPanelRow)]) -> String {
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
    (text, format!("sandboxes: {count} listed"))
}

/// The start of `id` that is long enough to name it among `ids`.
fn short(id: &str, ids: &BTreeSet<&str>) -> String {
    let length = id.chars().count();
    (8..length)
        .map(|end| id.chars().take(end).collect::<String>())
        .find(|start| {
            ids.iter()
                .filter(|id| id.starts_with(start.as_str()))
                .count()
                == 1
        })
        .unwrap_or_else(|| id.to_string())
}

/// What would be deleted by `command` with `--yes`.
fn preview(
    form: &str,
    command: &str,
    chosen: &[(usize, SandboxPanelRow)],
    sites: &[Site],
) -> Reply {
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
            "\n{SANDBOX_DELETE_WARNING}\n\nNothing was deleted. To do it, run `/sandboxes \
             {command} --yes`.\n"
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
    (text, "sandboxes: nothing deleted".to_string())
}

fn describe(row: &SandboxPanelRow) -> String {
    let id = md(&row.row.sandbox.session_id);
    format!("{} ({}, {id})", md(&row.title), row.use_text())
}

/// Does `action` to `chosen` and says what was done and what was not.
async fn change(
    access: &Access,
    configured: &Configured,
    sites: &[Site],
    action: SandboxAction,
    form: &str,
    chosen: Vec<(usize, SandboxPanelRow)>,
) -> Reply {
    let mut by_host = BTreeMap::<usize, Vec<SandboxPanelRow>>::new();
    for (index, row) in chosen {
        by_host.entry(index).or_default().push(row);
    }
    let changes = by_host
        .into_iter()
        .map(|(index, rows)| access.change(configured, index, action, rows));
    let mut all = Outcome::default();
    for outcome in join_all(changes).await {
        all.done.extend(outcome.done);
        all.left.extend(outcome.left);
    }
    let past = action.past();
    let mut text = format!("From: /sandboxes {form}\n");
    if !all.done.is_empty() {
        let _ = write!(text, "\n[ok] These were {past}:\n\n"); // INTENTIONAL: writing to a String cannot fail
        for title in &all.done {
            let _ = writeln!(text, "- {}", md(title)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    if !all.left.is_empty() {
        let _ = write!(text, "\n[warn] These were not {past}:\n\n"); // INTENTIONAL: writing to a String cannot fail
        for (title, why) in &all.left {
            let _ = writeln!(text, "- {}: {}", md(title), md(why)); // INTENTIONAL: writing to a String cannot fail
        }
    }
    text.push_str(&unlisted(sites));
    let (done, left) = (all.done.len(), all.left.len());
    let status = match left {
        0 => format!("sandboxes: {done} {past}"),
        _ => format!("sandboxes: {done} {past}, {left} not"),
    };
    (text, status)
}

fn refusal(form: &str, problem: &str, sites: &[Site]) -> Reply {
    let text = format!("From: /sandboxes {form}\n\n[warn] {problem}\n");
    (
        text + &unlisted(sites),
        "sandboxes: nothing done".to_string(),
    )
}

/// The backends that could not be listed, and why.
fn unlisted(sites: &[Site]) -> String {
    let failed = sites.iter().filter_map(|site| {
        let reason = site.rows.as_ref().err()?;
        let name = md(&site.names);
        Some(format!(
            "\n[warn] {name} could not be listed: {}\n",
            md(reason)
        ))
    });
    failed.collect()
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
         | `/sandboxes cleanup [--yes]` | Delete the sandboxes of all archived and deleted sessions |\n\
         | `/sandboxes help` | Show this help |\n\n\
         `<session>` is a session's id, or at least the first {MIN_PREFIX} characters of it. \
         Without `--yes`, `delete` and `cleanup` only say what they would delete. \
         {SANDBOX_DELETE_WARNING}\n\n\
         A sandbox in use is left alone. This codemason only knows of the turns that run in it, \
         not of those in another one."
    )
}
