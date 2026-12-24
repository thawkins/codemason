//! What the research viewer's Comparison and Updates tabs show: the saved
//! comparison of an item, and the newsletters of a tracker.
//!
//! The files are read on the blocking pool. Each read has a number, and an answer
//! is taken only while its number is the one waited for, so that one which arrives
//! after another item, edition or file was opened is dropped.
//!
//! The texts of a comparison and a newsletter come from pages and a model, and a
//! file can have been edited by hand. [`item_link`] decides what a link in one may
//! open: a web page, or a report in the item's own folder.
//!
//! Dependencies: `codemason-research` (the files and what they mean).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use codemason_research::recipe::compare::{
    comparison_path, load_comparison, newest_comparison_stamp,
};
use codemason_research::recipe::track::{is_report_file, saved_editions, update_path};
use codemason_research::{ExportFormat, ExportWhich, ResearchIo, ResearchKind, ResearchName};

pub use codemason_research::recipe::Evidence;
pub use codemason_research::recipe::compare::{
    Cell, CellState, Comparison, Ranked, cell_support, option_support, rank_text, standing,
    verdict_reasons,
};
pub use codemason_research::recipe::track::Edition;
pub use codemason_research::support::{Support, support_text};

use crate::app::session_ops::recover_poisoned;

/// Something that is read from a file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Reading<T> {
    /// Nobody asked for it.
    #[default]
    NotAsked,
    /// It is being read.
    Waiting,
    /// What the file holds.
    Ready(T),
    /// Why it cannot be read.
    Failed(String),
}

impl<T> From<Result<T, String>> for Reading<T> {
    fn from(read: Result<T, String>) -> Self {
        match read {
            Ok(found) => Self::Ready(found),
            Err(why) => Self::Failed(why),
        }
    }
}

/// A comparison and the day of its file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedComparison {
    /// The day, as in the file's name: `2026-12-22`.
    pub day: String,
    /// What the file holds.
    pub comparison: Comparison,
}

/// A report and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedReport {
    /// The report's file.
    pub path: PathBuf,
    /// Its text, without the frontmatter.
    pub markdown: String,
}

/// What a read found, or why it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// The comparison; `None` when the item has none.
    Comparison(Result<Option<Box<SavedComparison>>, String>),
    /// The editions with a newsletter, newest first.
    Editions(Result<Vec<Edition>, String>),
    /// The text of the open newsletter, without the frontmatter.
    Newsletter(Result<String, String>),
    /// The item's newest report.
    Report(Result<SavedReport, String>),
}

/// The answer to one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The number of the read.
    pub request: u64,
    /// What it found.
    pub found: Found,
}

/// Which files of an item the viewer opens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wanted {
    /// The type of the item.
    pub kind: ResearchKind,
    /// The day of the comparison to show, when a report of that day was opened. The
    /// newest one is shown when there is none of that day.
    pub day: Option<String>,
    /// The edition to open; `None` for the newest.
    pub edition: Option<Edition>,
    /// Read the item's report too: another file was opened.
    pub report: bool,
}

/// What the viewer's Comparison and Updates tabs have of the open item.
#[derive(Debug, Default)]
pub struct ResearchDocuments {
    /// The research root of the item.
    pub root: PathBuf,
    /// The item.
    pub name: String,
    /// Its comparison; `None` when it has none.
    pub comparison: Reading<Option<Box<SavedComparison>>>,
    /// Its editions with a newsletter, newest first.
    pub editions: Reading<Vec<Edition>>,
    /// The open edition.
    pub edition: Option<Edition>,
    /// The newsletter of [`Self::edition`].
    pub newsletter: Reading<String>,
    /// Its newest report, when [`Wanted::report`] asked for it.
    pub report: Reading<SavedReport>,
    /// The number of the last read.
    last: u64,
    /// The numbers that are waited for.
    waits: Waits,
    /// Where the reads leave their answers.
    inbox: Arc<Mutex<Vec<Answer>>>,
}

/// The number of the read that each part waits for.
#[derive(Debug, Default)]
struct Waits {
    comparison: Option<u64>,
    editions: Option<u64>,
    newsletter: Option<u64>,
    report: Option<u64>,
}

impl ResearchDocuments {
    /// Whether an answer is still to come.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        let waits = &self.waits;
        [
            waits.comparison,
            waits.editions,
            waits.newsletter,
            waits.report,
        ]
        .iter()
        .any(Option::is_some)
    }

    /// The number of the last read, which its answer has.
    #[must_use]
    pub fn last_request(&self) -> u64 {
        self.last
    }

    /// Take `answer`, unless nothing waits for it any more.
    ///
    /// # Returns
    /// Whether it was taken.
    pub fn accept(&mut self, answer: Answer) -> bool {
        let request = Some(answer.request);
        let waits = &mut self.waits;
        let wait = match answer.found {
            Found::Comparison(_) => &mut waits.comparison,
            Found::Editions(_) => &mut waits.editions,
            Found::Newsletter(_) => &mut waits.newsletter,
            Found::Report(_) => &mut waits.report,
        };
        if *wait != request {
            tracing::debug!("research viewer: an answer for something that is closed");
            return false;
        }
        *wait = None;
        match answer.found {
            Found::Comparison(read) => self.comparison = read.into(),
            Found::Newsletter(read) => self.newsletter = read.into(),
            Found::Report(read) => self.report = read.into(),
            Found::Editions(read) => {
                if let (Ok(editions), None) = (&read, &self.edition)
                    && let Some(newest) = editions.first().cloned()
                {
                    self.open_edition(newest);
                }
                self.editions = read.into();
            }
        }
        true
    }

    /// Take every answer that has arrived.
    ///
    /// # Returns
    /// Whether an answer is still to come.
    pub fn poll(&mut self) -> bool {
        let arrived = std::mem::take(&mut *recover_poisoned(
            self.inbox.lock(),
            "research_documents",
        ));
        for answer in arrived {
            self.accept(answer);
        }
        self.is_waiting()
    }

    /// Open the newsletter of `edition`.
    pub fn open_edition(&mut self, edition: Edition) {
        let Ok(name) = ResearchName::try_new(&self.name) else {
            return;
        };
        let path = update_path(&self.root, &name, &edition);
        self.edition = Some(edition);
        self.newsletter = Reading::Waiting;
        let request = self.start(Found::Newsletter, move || {
            let text = std::fs::read_to_string(&path).map_err(|e| cannot_read(&path, &e))?;
            Ok(ResearchIo::split_frontmatter(&text).1)
        });
        self.waits.newsletter = Some(request);
    }

    /// Run `read` on the blocking pool, or at once where there is none. Its answer is
    /// a `found`.
    ///
    /// # Returns
    /// The number of the read.
    fn start<T: 'static>(
        &mut self,
        found: fn(Result<T, String>) -> Found,
        read: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> u64 {
        self.last += 1;
        let request = self.last;
        let inbox = Arc::clone(&self.inbox);
        let job = move || {
            let found = found(read());
            recover_poisoned(inbox.lock(), "research_documents").push(Answer { request, found });
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::spawn_blocking(job);
        } else {
            job();
        }
        request
    }
}

/// The message for a file that cannot be read.
fn cannot_read(path: &Path, error: &std::io::Error) -> String {
    let file = path.file_name().unwrap_or(path.as_os_str());
    format!("{} cannot be read: {error}", file.to_string_lossy())
}

/// The comparison of `day`, else the newest one.
fn read_comparison(
    root: &Path,
    name: &ResearchName,
    day: Option<String>,
) -> Result<Option<Box<SavedComparison>>, String> {
    let day = day.filter(|day| comparison_path(root, name, day).is_file());
    let day = match day {
        Some(day) => Some(day),
        None => newest_comparison_stamp(root, name).map_err(|e| e.to_string())?,
    };
    let Some(day) = day else {
        return Ok(None);
    };
    let comparison =
        load_comparison(&comparison_path(root, name, &day)).map_err(|e| e.to_string())?;
    Ok(Some(Box::new(SavedComparison { day, comparison })))
}

/// The finished editions, and `opened` when it has a newsletter.
fn read_editions(
    root: &Path,
    name: &ResearchName,
    opened: Option<Edition>,
) -> Result<Vec<Edition>, String> {
    let mut editions =
        saved_editions(root, name).map_err(|e| format!("the item's folder cannot be read: {e}"))?;
    // Its newsletter is on the screen, so the list has it too.
    editions.extend(opened.filter(|edition| update_path(root, name, edition).is_file()));
    editions.sort_unstable_by(|a, b| b.cmp(a));
    editions.dedup();
    Ok(editions)
}

/// The newest report in the item's folder `dir`.
fn read_report(dir: &Path) -> Result<SavedReport, String> {
    let path = crate::app::research_menu::report_path(dir)
        .ok_or_else(|| "this item has no report".to_string())?;
    let text = std::fs::read_to_string(&path).map_err(|e| cannot_read(&path, &e))?;
    let markdown = ResearchIo::split_frontmatter(&text).1;
    Ok(SavedReport { path, markdown })
}

/// What a link in a document of an item opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemLink {
    /// A web page.
    Web(String),
    /// A report in the item's folder.
    Report(PathBuf),
    /// Nothing: it leads somewhere else.
    Nowhere,
}

/// What the link `target`, in a document in the item's `folder`, opens.
///
/// Only a web address, or the plain name of a report that is in that folder and no
/// link out of it, leads anywhere.
///
/// # Arguments
/// * `folder` - the item's folder.
/// * `target` - the link as the document has it.
#[must_use]
pub fn item_link(folder: &Path, target: &str) -> ItemLink {
    let web = |scheme: &str| {
        let start = target.get(..scheme.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    };
    if web("https://") || web("http://") {
        return ItemLink::Web(target.to_string());
    }
    if !is_report_file(target) {
        return ItemLink::Nowhere;
    }
    let path = folder.join(target);
    let real = |path: &Path| path.canonicalize().ok();
    let inside = real(&path)
        .is_some_and(|file| file.is_file() && file.parent().map(Path::to_path_buf) == real(folder));
    if inside {
        ItemLink::Report(path)
    } else {
        ItemLink::Nowhere
    }
}

impl crate::app::App {
    /// Start reading what the Comparison and Updates tabs show of item `name`. What
    /// they had of another item is dropped.
    ///
    /// # Arguments
    /// * `root` - the `research` folder that has the item.
    /// * `name` - the item.
    /// * `wanted` - which of its files to open.
    pub fn research_documents_open(&mut self, root: PathBuf, name: &str, wanted: Wanted) {
        let documents = &mut self.research_documents;
        // The numbers go on, so that no answer from before can match.
        let last = documents.last;
        **documents = ResearchDocuments {
            root: root.clone(),
            name: name.to_string(),
            last,
            ..ResearchDocuments::default()
        };
        let Ok(name) = ResearchName::try_new(name) else {
            return;
        };
        if wanted.report {
            let dir = ResearchIo::item_dir(&root, &name);
            documents.report = Reading::Waiting;
            documents.waits.report =
                Some(documents.start(Found::Report, move || read_report(&dir)));
        }
        match wanted.kind {
            ResearchKind::Report => {}
            ResearchKind::Compare => {
                documents.comparison = Reading::Waiting;
                let read = move || read_comparison(&root, &name, wanted.day);
                documents.waits.comparison = Some(documents.start(Found::Comparison, read));
            }
            ResearchKind::Track => {
                documents.editions = Reading::Waiting;
                if let Some(edition) = wanted.edition.clone() {
                    documents.open_edition(edition);
                }
                let read = move || read_editions(&root, &name, wanted.edition);
                documents.waits.editions = Some(documents.start(Found::Editions, read));
            }
        }
    }

    /// Export the newsletter of `edition` of item `name` from the viewer. The result
    /// line names the written file.
    ///
    /// # Arguments
    /// * `name` - the item's name.
    /// * `edition` - the edition that is open.
    /// * `format` - the export format the menu entry names.
    pub fn research_export_edition_from_menu(
        &mut self,
        name: &str,
        edition: Edition,
        format: ExportFormat,
    ) {
        self.session.force_new_message = true;
        if tokio::runtime::Handle::try_current().is_err() || !self.ensure_session() {
            return;
        }
        let edition = Some(edition);
        let manager = codemason_research::ResearchManager::new(self.cwd_path.join("research"));
        self.spawn_research_export(manager, name, format, ExportWhich::Update { edition });
    }
}
