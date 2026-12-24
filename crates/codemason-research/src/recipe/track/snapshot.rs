//! An edition of a tracker, and `SNAPSHOT-<edition>.json`.
//!
//! A snapshot holds every item with its own quotes and links, so a later run
//! that rewrites `sources/` changes nothing in it. It is never overwritten.
//!
//! Depends on [`crate::io`] for the item's folder and
//! [`crate::support`](mod@crate::support) for how well its pages back an item.

use std::collections::BTreeMap;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use super::items::TrackItem;
use super::{Changes, parse_day};
use crate::io::{ResearchIo, ResearchIoError};
use crate::manager::ResearchError;
use crate::recipe::evidence::Evidence;
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::research_name::ResearchName;
use crate::source::Source;
use crate::support::{
    Copies, SitePage, SiteType, Support, evidence_support, find_copies, lenient_site_types,
    settled_site_types,
};

/// The version written into [`Snapshot::version`]. Raise it when an older
/// build would misread the file.
pub const SNAPSHOT_VERSION: u32 = 1;

/// One run of a tracker: a day, and which run of that day.
///
/// It is written `2026-12-22` for the first run of the day and `2026-12-22-2`
/// for the second. Editions are ordered by day and then by number, so `-10`
/// follows `-9`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Edition {
    /// The day, as `YYYY-MM-DD`.
    pub date: String,
    /// Which run of the day it is, from 1.
    pub run: u32,
}

/// A text that is not an [`Edition`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an edition, such as 2026-12-22 or 2026-12-22-2")]
pub struct InvalidEdition(pub String);

impl fmt::Display for Edition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.date)?;
        if self.run > 1 {
            write!(f, "-{}", self.run)?;
        }
        Ok(())
    }
}

impl FromStr for Edition {
    type Err = InvalidEdition;

    /// Read an edition in exactly the form it is written in: `-0`, `-1`, `-02`
    /// and a day that does not exist are refused.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidEdition(text.to_string());
        let (date, rest) = text.split_at_checked(10).ok_or_else(invalid)?;
        let run = match rest.strip_prefix('-') {
            None if rest.is_empty() => 1,
            None => return Err(invalid()),
            Some(run) => run.parse().map_err(|_| invalid())?,
        };
        let edition = Self {
            date: date.to_string(),
            run,
        };
        // Written back it must be the same text, which rules out "-0", "-1",
        // "-02" and "-+2".
        if !is_day(date) || edition.to_string() != text {
            return Err(invalid());
        }
        Ok(edition)
    }
}

/// Whether `text` is a day that exists, written as `YYYY-MM-DD`.
fn is_day(text: &str) -> bool {
    // chrono also reads "2026-1-2" and " 2026-01-02".
    parse_day(text).is_some_and(|day| day.format("%Y-%m-%d").to_string() == text)
}

impl TryFrom<String> for Edition {
    type Error = InvalidEdition;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Edition> for String {
    fn from(edition: Edition) -> Self {
        edition.to_string()
    }
}

/// Every item a tracker knows, as of one edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// [`SNAPSHOT_VERSION`] when it was written.
    #[serde(default)]
    pub version: u32,
    /// The edition.
    pub edition: Edition,
    /// The tracker's topic.
    #[serde(default)]
    pub topic: String,
    /// The report the tracker was started from, when it was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_from: Option<StartedFrom>,
    /// The items, live and ended, in the order they were first added.
    pub items: Vec<TrackItem>,
    /// The type of each site that a page of the items is on, or was in an
    /// earlier edition. A site keeps the type that is here. One without a type
    /// got no usable answer, or was left out of the ask, so the next run
    /// asks about it again: [`SiteType::Unknown`] is here only when the model
    /// said that it cannot tell.
    #[serde(default, deserialize_with = "lenient_site_types")]
    pub site_types: BTreeMap<String, SiteType>,
    /// The pages of one item that carry nearly the same text, found in this
    /// edition or an earlier one. They stay as long as an item has both pages, so
    /// that [`item_support`] is the same in an edition that does not read them.
    #[serde(default)]
    pub copies: Copies,
}

/// How well the pages back what a tracker says of `item`, or `None` when no web
/// page does.
///
/// For a live item these are the pages that report it or gave one of its
/// details, and for an ended one the page that says it ended. A maker's own page
/// counts more than it does for a judgement. Whether another page says otherwise
/// is not known, because the dates of the pages settle that. With the types and
/// copies of the item's [`Snapshot`] it is the score of that edition's documents.
///
/// # Arguments
/// * `item` - the item.
/// * `site_types` - the types of the sites, as in [`Snapshot::site_types`].
/// * `copies` - the pages with one text, as in [`Snapshot::copies`]. Pages that
///   were never compared count separately.
#[must_use]
pub fn item_support(
    item: &TrackItem,
    site_types: &BTreeMap<String, SiteType>,
    copies: &Copies,
) -> Option<Support> {
    let backing: Vec<&Evidence> = if item.ended {
        item.ending.iter().map(|end| &end.evidence).collect()
    } else {
        item.evidence.iter().chain(item.details.values()).collect()
    };
    evidence_support(&backing, site_types, copies, true, None)
}

/// Every page that `item` records.
fn recorded(item: &TrackItem) -> impl Iterator<Item = &Evidence> {
    let ending = item.ending.iter().map(|end| &end.evidence);
    let evidence = item.evidence.iter().chain(item.details.values());
    evidence.chain(ending)
}

/// Settle the type of every site that `snapshot` and `changes` cite and that has
/// none yet.
///
/// # Returns
/// A note for the report when the ask failed or left sites out.
///
/// # Errors
/// [`RecipeError::Cancelled`] when the run is stopped.
pub(super) async fn sort_sites(
    model: &RecipeModel,
    snapshot: &mut Snapshot,
    changes: &Changes,
) -> Result<Option<String>, RecipeError> {
    let mut pages = SitePage::of_evidence(snapshot.items.iter().map(|item| {
        // The newsletter cites the page of an earlier value too.
        let changed = changes.changed.iter();
        let changed = changed.filter(|change| change.item.id == item.id);
        let before = changed.flat_map(|change| change.details.iter().map(|d| &d.before));
        recorded(item).chain(before).collect()
    }));
    pages.retain(|page| !snapshot.site_types.contains_key(&page.site));
    let (types, note) = settled_site_types(Some(model), &pages).await;
    model.unless_cancelled(async {}).await?;
    snapshot.site_types.extend(types);
    Ok(note)
}

/// Add to the copies of `snapshot` those that `pages` show, and drop the ones that
/// no item has the pages of any more.
///
/// # Errors
/// [`RecipeError::Cancelled`] when the run is stopped.
pub(super) async fn add_copies(
    model: &RecipeModel,
    snapshot: &mut Snapshot,
    pages: &[&Source],
) -> Result<(), RecipeError> {
    let items = snapshot.items.iter();
    let items = items.map(|item| recorded(item).collect()).collect();
    let found = find_copies(items, pages, &snapshot.copies);
    let found = model.unless_cancelled(found).await?;
    snapshot.copies.add(found);
    let used = snapshot.items.iter().flat_map(recorded);
    snapshot.copies.keep_only(used);
    Ok(())
}

/// The report that became a tracker's first edition. The file can be edited by
/// hand, so neither text is taken as it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedFrom {
    /// The report's day, as `YYYY-MM-DD`.
    pub date: String,
    /// The report's file name in the item's folder.
    pub file: String,
    /// At least one of its pages was read from the text in `sources/`, which
    /// can be a model's summary, and not in full.
    #[serde(default)]
    pub saved_texts: bool,
}

/// Where the snapshot of item `name` for `edition` is.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `edition` - the edition.
#[must_use]
pub fn snapshot_path(root: &Path, name: &ResearchName, edition: &Edition) -> PathBuf {
    ResearchIo::item_dir(root, name).join(format!("SNAPSHOT-{edition}.json"))
}

/// Where the newsletter of item `name` for `edition` is.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `edition` - the edition.
#[must_use]
pub fn update_path(root: &Path, name: &ResearchName, edition: &Edition) -> PathBuf {
    ResearchIo::item_dir(root, name).join(format!("UPDATE-{edition}.md"))
}

/// The part of the file that says which build can read the rest.
#[derive(Deserialize)]
struct Header {
    #[serde(default)]
    version: u64,
}

/// The error for the snapshot file of `edition`.
fn unusable(edition: &Edition, reason: String) -> RecipeError {
    RecipeError::Snapshot {
        file: format!("SNAPSHOT-{edition}.json"),
        reason,
    }
}

/// The names of the files in the item's folder; none when it has no folder.
async fn item_files(root: &Path, name: &ResearchName) -> Result<Vec<String>, RecipeError> {
    let failed = |e: std::io::Error| ResearchError::from(ResearchIoError::Io(e));
    let mut entries = match tokio::fs::read_dir(ResearchIo::item_dir(root, name)).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(failed(e).into()),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(failed)? {
        files.extend(entry.file_name().into_string());
    }
    Ok(files)
}

/// The edition in a file name, when it is `prefix`, an edition and `suffix`.
fn edition_in(file: &str, prefix: &str, suffix: &str) -> Option<Edition> {
    let edition = file.strip_prefix(prefix)?.strip_suffix(suffix)?;
    edition.parse().ok()
}

/// The newest snapshot of item `name`, or `None` when it has none.
///
/// The file name says which edition it is: it decides the order, and replaces
/// an edition inside the file that differs. A file whose name is not of the
/// form `SNAPSHOT-<edition>.json` is ignored. A file edited by hand is
/// accepted as long as the parts [`TrackItem`] needs are there. Its texts are
/// as they are in the file, so a renderer must not take them as cleaned.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Errors
/// [`RecipeError::Snapshot`], which names the file, when the newest one cannot
/// be read, is not a snapshot, or was written by a newer version. An older one
/// is never returned instead: the run would report old news as new.
/// [`RecipeError::Io`] when the folder cannot be read.
pub async fn newest_snapshot(
    root: &Path,
    name: &ResearchName,
) -> Result<Option<Snapshot>, RecipeError> {
    let newest = item_files(root, name)
        .await?
        .iter()
        .filter_map(|file| edition_in(file, "SNAPSHOT-", ".json"))
        .max();
    let Some(edition) = newest else {
        return Ok(None);
    };
    let unusable = |reason: String| unusable(&edition, reason);
    let text = ResearchIo::read_file(snapshot_path(root, name, &edition))
        .await
        .map_err(|e| unusable(e.to_string()))?;
    // The version first: a newer file need not have this build's fields.
    let header: Header = serde_json::from_str(&text).map_err(|e| unusable(e.to_string()))?;
    if header.version > u64::from(SNAPSHOT_VERSION) {
        return Err(unusable(format!(
            "it was written by a newer codemason (snapshot version {}; this one reads up to \
             {SNAPSHOT_VERSION})",
            header.version
        )));
    }
    let mut snapshot: Snapshot =
        serde_json::from_str(&text).map_err(|e| unusable(e.to_string()))?;
    snapshot.items.iter_mut().for_each(TrackItem::clean_names);
    Ok(Some(Snapshot {
        edition,
        ..snapshot
    }))
}

/// The newsletter of item `name` for `edition`, when that edition is finished.
///
/// A run writes its snapshot last. A newsletter without one is left over from a
/// run that was killed in between, and the next run does not build on it, so it
/// is not taken as an edition.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `edition` - the edition.
#[must_use]
pub fn saved_update(root: &Path, name: &ResearchName, edition: &Edition) -> Option<PathBuf> {
    let update = update_path(root, name, edition);
    (update.is_file() && snapshot_path(root, name, edition).is_file()).then_some(update)
}

/// Every edition of item `name` that has a newsletter [`saved_update`] accepts,
/// newest first. Files whose name holds no edition are ignored. It blocks.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
///
/// # Errors
/// When the item's folder cannot be read.
pub fn saved_editions(root: &Path, name: &ResearchName) -> std::io::Result<Vec<Edition>> {
    let mut editions: Vec<Edition> = std::fs::read_dir(ResearchIo::item_dir(root, name))?
        .flatten()
        .filter_map(|entry| edition_in(entry.file_name().to_str()?, "UPDATE-", ".md"))
        .filter(|edition| saved_update(root, name, edition).is_some())
        .collect();
    editions.sort_unstable_by(|a, b| b.cmp(a));
    Ok(editions)
}

/// The newest newsletter of item `name` that [`saved_update`] accepts, or
/// `None` when it has none. Files whose name holds no edition are ignored.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
#[must_use]
pub fn newest_update(root: &Path, name: &ResearchName) -> Option<PathBuf> {
    let editions = saved_editions(root, name).ok()?;
    saved_update(root, name, editions.first()?)
}

/// The edition for a run on the day `date`. It is after every edition on disk.
///
/// That is the first of `date`, or one more than the last of that day. When the
/// newest edition is from a later day, because the clock or the time zone went
/// back, it is the next one of that later day: an edition before the newest
/// would never be read again.
///
/// Newsletters (`UPDATE-<edition>.md`) count as well as snapshots. A run that
/// stopped between writing the two has used its edition, because neither file
/// is ever rewritten.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `date` - the day, as `YYYY-MM-DD`.
///
/// # Errors
/// [`RecipeError::Snapshot`] when `date` is not a day or no number is left for
/// it, [`RecipeError::Io`] when the item's folder cannot be read.
pub async fn next_edition(
    root: &Path,
    name: &ResearchName,
    date: &str,
) -> Result<Edition, RecipeError> {
    let first = Edition {
        date: date.to_string(),
        run: 1,
    };
    if !is_day(date) {
        return Err(unusable(&first, "its date is not a day".to_string()));
    }
    let newest = item_files(root, name)
        .await?
        .iter()
        .filter_map(|file| {
            edition_in(file, "SNAPSHOT-", ".json").or_else(|| edition_in(file, "UPDATE-", ".md"))
        })
        .max();
    let Some(newest) = newest.filter(|newest| *newest >= first) else {
        return Ok(first);
    };
    let run = newest.run.checked_add(1).ok_or_else(|| {
        let reason = "no edition can follow it on that day".to_string();
        unusable(&newest, reason)
    })?;
    Ok(Edition { run, ..newest })
}

/// Save `snapshot` for item `name` in one step, and return where it is.
///
/// # Arguments
/// * `root` - the `research/` folder.
/// * `name` - the item.
/// * `snapshot` - the snapshot, whose edition names the file.
///
/// # Errors
/// [`RecipeError::Snapshot`] when that edition has a file already, which is
/// left as it is; [`RecipeError::Io`] when the file cannot be written.
pub async fn save_snapshot(
    root: &Path,
    name: &ResearchName,
    snapshot: &Snapshot,
) -> Result<PathBuf, RecipeError> {
    save_snapshot_then(root, name, snapshot, || ()).await?;
    Ok(snapshot_path(root, name, &snapshot.edition))
}

/// [`save_snapshot`], with `placed` called as [`save_new`] says.
pub(super) async fn save_snapshot_then<T: Send + 'static>(
    root: &Path,
    name: &ResearchName,
    snapshot: &Snapshot,
    placed: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RecipeError> {
    let edition = &snapshot.edition;
    let path = snapshot_path(root, name, edition);
    let text = snapshot_text(snapshot)?;
    save_new(&path, &text, "a snapshot", placed).await
}

/// The text of the file of `snapshot`.
///
/// # Errors
/// [`RecipeError::Snapshot`] when it cannot be written as JSON.
pub(super) fn snapshot_text(snapshot: &Snapshot) -> Result<String, RecipeError> {
    serde_json::to_string_pretty(snapshot).map_err(|e| unusable(&snapshot.edition, e.to_string()))
}

/// Write the new file `path` in one step. `what` names its kind in the error.
///
/// `placed` is called as soon as the file is there, and dropped without a call
/// when it cannot be written. That holds when the run is stopped meanwhile too:
/// the file and the call are one step on a thread that a stop does not end. The
/// result of the call is then dropped.
///
/// # Errors
/// [`RecipeError::Snapshot`] when the file exists already, which is left as it
/// is; [`RecipeError::Io`] when it cannot be written.
pub(super) async fn save_new<T: Send + 'static>(
    path: &Path,
    text: &str,
    what: &str,
    placed: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RecipeError> {
    // Written in full under a name of its own first, so that a crash cannot
    // leave half a snapshot as the newest one.
    let staged = path.with_file_name(format!(".SNAPSHOT-{}.tmp", uuid::Uuid::new_v4()));
    ResearchIo::atomic_write(&staged, text)
        .await
        .map_err(ResearchError::from)?;
    let target = path.to_path_buf();
    let place = move || {
        let done = place_new(&staged, &target).map(|()| placed());
        // INTENTIONAL: best-effort cleanup, and a moved file is gone already
        let _ = std::fs::remove_file(&staged);
        done
    };
    let done = tokio::task::spawn_blocking(place).await;
    match done.unwrap_or_else(|e| Err(std::io::Error::other(e))) {
        Ok(result) => Ok(result),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(RecipeError::Snapshot {
            file: path.file_name().map_or_else(
                || path.display().to_string(),
                |file| file.to_string_lossy().into_owned(),
            ),
            reason: format!("it exists already, and {what} is never overwritten"),
        }),
        Err(e) => Err(ResearchError::from(ResearchIoError::Io(e)).into()),
    }
}

/// Give the file `staged` the name `path`, unless that is taken.
fn place_new(staged: &Path, path: &Path) -> std::io::Result<()> {
    // Unlike a rename, a link never replaces a file.
    match std::fs::hard_link(staged, path) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => {
            // Some file systems have no links.
            if path.try_exists()? {
                return Err(ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(staged, path)
        }
        placed => placed,
    }
}
