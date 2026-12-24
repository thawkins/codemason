//! A finished report as the first edition of a tracker.
//!
//! The items are read from the full texts of the report's own web pages, which
//! the project's source vault keeps for some time. Where it has not got the
//! capture that the report was made from, the text in `sources/` is read. That
//! one is a model's summary of the page when the report was made with a model,
//! and the file does not say so. Nothing is searched or fetched, and the
//! snapshot has the day of the report. The run then goes on as a second edition
//! does.
//!
//! The item stays a report until that edition is finished. [`Before`] holds
//! every file the run writes, so that one that fails or is stopped while writing
//! puts them back. It leaves alone what something else changed meanwhile.
//!
//! Depends on [`crate::cluster`] for which saved pages are the report's, and on
//! [`crate::source_vault`] for their full texts.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use super::render::Origin;
use super::snapshot::{StartedFrom, save_new};
use super::{Edition, Snapshot, parse_day};
use crate::cluster::listed_web_sources;
use crate::document::NO_BODY;
use crate::io::{
    ResearchIo, ResearchIoError, dated_stamp, is_dated_research_file_name, is_iso_date_component,
    uncloak_url,
};
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::kind::{ResearchKind, type_change_refusal};
use crate::recipe::markdown::web_address;
use crate::recipe::model::RecipeError;
use crate::research_name::ResearchName;
use crate::session::{open_project_vault, project_root_for};
use crate::source::Source;
use crate::source_vault::SourceVault;
use crate::status::ResearchStatus;

/// The finished report that a run turns into a tracker.
#[derive(Debug, Clone)]
// reason: the module is private, and CI refuses an unreachable `pub`.
#[allow(clippy::redundant_pub_crate)]
pub(crate) struct ReportOnDisk {
    /// Its day, as `YYYY-MM-DD`.
    pub(super) date: String,
    /// Its file name.
    pub(super) file: String,
}

impl ReportOnDisk {
    /// The report of item `name` that a run of type `kind` starts from, or
    /// `None` when it does not change the type of a finished item.
    ///
    /// It looks at the item on disk, so call it before the run changes that.
    ///
    /// # Errors
    /// [`ResearchError::Recipe`] when the item is finished and cannot become
    /// one of type `kind`, and those of reading it.
    pub(crate) async fn find(
        manager: &ResearchManager,
        name: &ResearchName,
        kind: ResearchKind,
    ) -> Result<Option<Self>, ResearchError> {
        if !ResearchIo::item_exists(manager.root(), name).await {
            return Ok(None);
        }
        let item = manager.show(name.as_str()).await?;
        match item.status {
            ResearchStatus::Complete | ResearchStatus::Archived => {}
            ResearchStatus::Draft | ResearchStatus::InProgress => return Ok(None),
        }
        if let Some(refusal) = type_change_refusal(item.kind, kind, name.as_str()) {
            return Err(ResearchError::Recipe(refusal));
        }
        if item.kind == kind {
            return Ok(None);
        }
        let path = ResearchIo::find_research_md(manager.root(), name).await?;
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        // The day of the run that wrote it, which its name has. An old report
        // without a date in its name was last written on its modified day.
        let date = file
            .strip_prefix("RESEARCH-")
            .and_then(|rest| rest.strip_suffix(".md"))
            .filter(|day| parse_day(day).is_some());
        Ok(Some(Self {
            date: date.map_or_else(|| dated_stamp(item.modified_at), str::to_string),
            file: file.into_owned(),
        }))
    }

    /// The edition it becomes.
    pub(super) fn edition(&self) -> Edition {
        Edition {
            date: self.date.clone(),
            run: 1,
        }
    }

    /// What the snapshots say of it.
    ///
    /// # Arguments
    /// * `saved_texts` - see [`StartedFrom::saved_texts`].
    pub(super) fn started_from(&self, saved_texts: bool) -> StartedFrom {
        StartedFrom {
            date: self.date.clone(),
            file: self.file.clone(),
            saved_texts,
        }
    }

    /// What this run compares with, when `left` is the item's newest snapshot.
    ///
    /// The item is still a report, so a conversion that was killed left the
    /// snapshot. It is used when it was made from this report. One from an
    /// earlier report stays on disk, and this report becomes the edition after
    /// it, which is `None` here.
    ///
    /// # Errors
    /// [`RecipeError::Snapshot`] when it is from another report and this one has
    /// no later edition, so that later runs would go on from the wrong one.
    pub(super) async fn goes_on_from(
        &self,
        root: &Path,
        name: &ResearchName,
        left: Snapshot,
    ) -> Result<Option<Snapshot>, RecipeError> {
        if let Some(from) = &left.started_from
            && from.date == self.date
            && self.is_file(root, name, &from.file).await?
        {
            return Ok(Some(left));
        }
        if left.edition < self.edition() {
            return Ok(None);
        }
        Err(RecipeError::Snapshot {
            file: format!("SNAPSHOT-{}.json", left.edition),
            reason: format!(
                "it was made from another report than {}, by a run that did not finish. Move it \
                 out of the folder and try again",
                self.file
            ),
        })
    }

    /// Whether `file` is this report or its copy.
    async fn is_file(
        &self,
        root: &Path,
        name: &ResearchName,
        file: &str,
    ) -> Result<bool, RecipeError> {
        if file == self.file {
            return Ok(true);
        }
        let copy = format!("REPORT-{}.md", self.date);
        // A copy with another text is of an earlier run of the report.
        Ok(file == copy && matches!(copied(root, name, &self.file, &copy).await, Ok(Some(_))))
    }

    /// Refuse a conversion that could not keep its copy of the report, before it
    /// asks, searches or reads anything. [`keep_copy`] looks again.
    ///
    /// # Arguments
    /// * `target` - the report file that the run is going to write.
    ///
    /// # Errors
    /// Those of [`keep_copy`].
    pub(super) async fn check_copy(
        &self,
        root: &Path,
        name: &ResearchName,
        target: &str,
    ) -> Result<(), RecipeError> {
        if let Some(copy) = self.copy_name(target) {
            copied(root, name, &self.file, &copy).await?;
        }
        Ok(())
    }

    /// The name of its copy, when the run writes `target` in its place. An old
    /// report without a date in its name is copied too: only a name with one is
    /// linked.
    pub(super) fn copy_name(&self, target: &str) -> Option<String> {
        let keeps_its_file = self.file != target && is_dated_research_file_name(&self.file);
        (!keeps_its_file).then(|| format!("REPORT-{}.md", self.date))
    }
}

/// The report's own web pages.
#[derive(Default)]
pub(super) struct ReportPages {
    /// The pages with a text, in the order of the report's references.
    pub(super) pages: Vec<Source>,
    /// At least one has the text saved in `sources/`, which can be a summary.
    pub(super) saved_texts: bool,
}

/// The report's own web pages, with the texts that the source vault or
/// `sources/` has of them. A page without a file or a text is left out.
///
/// A vault that cannot be read is logged, and the texts in `sources/` are used.
///
/// # Errors
/// [`RecipeError::NoReportText`] when no page is left, and [`RecipeError::Io`]
/// when the folder cannot be read.
pub(super) async fn report_pages(
    root: &Path,
    name: &ResearchName,
) -> Result<ReportPages, RecipeError> {
    let vault = open_project_vault(project_root_for(root)).await;
    let (root, name) = (root.to_path_buf(), name.clone());
    let read = move || -> Result<ReportPages, ResearchIoError> {
        let folder = ResearchIo::sources_dir(&root, &name);
        let mut found = ReportPages::default();
        if !folder.is_dir() {
            return Ok(found);
        }
        for listed in listed_web_sources(&root, &name)? {
            let file = std::fs::read_to_string(folder.join(listed.file))?;
            let Some((mut page, captured)) = saved_page(&file) else {
                continue;
            };
            let full = vault
                .as_deref()
                .and_then(|vault| full_text(vault, page.path_or_url(), captured?));
            let in_full = full.is_some();
            if let (Source::Web { body, .. }, Some(full)) = (&mut page, full) {
                *body = full;
            }
            if page.body().is_some_and(|body| !body.is_empty()) {
                found.saved_texts |= !in_full;
                found.pages.push(page);
            }
        }
        Ok(found)
    };
    let found = tokio::task::spawn_blocking(read).await;
    let found = found.unwrap_or_else(|e| Err(ResearchIoError::Io(std::io::Error::other(e))));
    let found = found.map_err(ResearchError::from)?;
    if found.pages.is_empty() {
        return Err(RecipeError::NoReportText);
    }
    if found.saved_texts {
        tracing::warn!("research: not every page of the report is in the source vault");
    }
    Ok(found)
}

/// The text that `vault` has of the page `url` as captured at `captured`, or
/// `None` when it has no text or only another capture's.
///
/// The two times must be the same, without a tolerance. The gatherer reads the
/// clock once for a capture and gives that time to the source and to the vault,
/// for a searched page and for a `--from-url` one, and a page it takes from the
/// vault keeps the vault's time. Both are written with all their digits. So any
/// difference means another fetch of the page. A later one can hold news from
/// after the report, which would then not be reported as added. An earlier one,
/// which the vault keeps for a day when the page is fetched again, is not what
/// the report was made from either.
fn full_text(vault: &SourceVault, url: &str, captured: DateTime<Utc>) -> Option<String> {
    let kept = vault.find_by_url(url).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "research: a page cannot be looked up in the source vault");
        None
    })?;
    let text = kept.body_text.trim();
    (kept.fetch_timestamp == captured && !text.is_empty()).then(|| text.to_string())
}

/// The page in the text of a `sources/web-<n>.md`, as
/// [`render_supporting_file`](crate::document::render_supporting_file) writes
/// it, and when it was captured, if that can be read. `None` when it is no such
/// file or has no web address. The page's body is empty when it has no text.
fn saved_page(file: &str) -> Option<(Source, Option<DateTime<Utc>>)> {
    let (header, body) = file.split_once("\n```text\n")?;
    let body = body.trim_end().strip_suffix("```")?.trim();
    let body = if body == NO_BODY { "" } else { body };
    // The first line of a kind counts: a page's title comes after the address,
    // and could hold a line that looks like one.
    let value = |key: &str| header.lines().find_map(|line| line.strip_prefix(key));
    let day = |key: &str| -> Option<DateTime<Utc>> { value(key)?.trim().parse().ok() };
    let captured = day("- Captured (UTC): ");
    let url = uncloak_url(value("- URL: ")?.trim());
    web_address(&url)?;
    let page = Source::Web {
        url,
        title: value("- Title: ").unwrap_or_default().trim().to_string(),
        captured_at: captured.unwrap_or_else(Utc::now),
        published_at: day("- Published (UTC): "),
        body_path: PathBuf::from("sources/web-01.md"),
        body: body.to_string(),
        relevance: String::new(),
        search_tool: String::new(),
        search_engine: String::new(),
        content_type: None,
        page_type: None,
        media_type: "page".to_string(),
        language: None,
        author: None,
        oa_recovery: None,
    };
    Some((page, captured))
}

/// How the editions name the report of `from`.
///
/// The snapshot can be edited by hand, so a link is made only to a report in
/// the item's own folder.
///
/// # Arguments
/// * `previous` - the edition this run compares with.
/// * `copied` - the file that this run is about to write as the copy.
pub(super) fn origin(
    root: &Path,
    name: &ResearchName,
    from: &StartedFrom,
    previous: &Edition,
    copied: Option<&str>,
) -> Origin {
    let exists = || ResearchIo::item_dir(root, name).join(&from.file).is_file();
    let there = is_report_file(&from.file) && (copied == Some(from.file.as_str()) || exists());
    Origin {
        day: parse_day(&from.date),
        file: there.then(|| from.file.clone()),
        saved_texts: from.saved_texts,
        compared: previous.run == 1 && previous.date == from.date,
    }
}

/// Whether `file` is `RESEARCH-<date>.md` or `REPORT-<date>.md`: a report's plain
/// file name, without a folder.
#[must_use]
pub fn is_report_file(file: &str) -> bool {
    let copy = file.strip_prefix("REPORT-");
    let copy = copy.and_then(|rest| rest.strip_suffix(".md"));
    is_dated_research_file_name(file) || copy.is_some_and(is_iso_date_component)
}

/// A file that a conversion writes.
struct Written {
    path: PathBuf,
    /// What was there, or `None` when there was no such file.
    before: Option<Vec<u8>>,
    /// What the run writes.
    text: String,
}

/// The files that a conversion writes, as they were.
pub(super) struct Before(Vec<Written>);

impl Before {
    /// Read what the run is about to replace.
    ///
    /// # Arguments
    /// * `files` - every file of the run that has to go when it does not
    ///   finish, with the text it writes.
    ///
    /// # Errors
    /// [`RecipeError::Io`] when one cannot be read.
    pub(super) async fn read(files: Vec<(PathBuf, String)>) -> Result<Self, RecipeError> {
        let mut written = Vec::with_capacity(files.len());
        for (path, text) in files {
            let before = bytes_of(&path).await;
            let before = before.map_err(|e| ResearchError::from(ResearchIoError::Io(e)))?;
            written.push(Written { path, before, text });
        }
        Ok(Self(written))
    }

    /// Put every file back as it was. One that has neither the old text nor that
    /// of the run was changed by something else meanwhile and is left alone, as
    /// is every file that the run did not write. What is not put back is named
    /// in the log.
    pub(super) async fn restore(&self) {
        for file in &self.0 {
            let path = file.path.display();
            match file.put_back().await {
                Ok(true) => {}
                Ok(false) => {
                    tracing::warn!(%path, "research: a file changed meanwhile is not restored");
                }
                Err(e) => {
                    tracing::warn!(%path, error = %e, "research: a file of the report is not restored");
                }
            }
        }
    }
}

impl Written {
    /// Undo the write. `false` when the file is neither as before nor as written.
    async fn put_back(&self) -> std::io::Result<bool> {
        let now = bytes_of(&self.path).await?;
        if now == self.before {
            return Ok(true);
        }
        if now.as_deref() != Some(self.text.as_bytes()) {
            return Ok(false);
        }
        match &self.before {
            None => tokio::fs::remove_file(&self.path).await?,
            Some(bytes) => {
                // In one step, so that a kill meanwhile leaves no half report.
                let staged = format!(".RESTORE-{}.tmp", uuid::Uuid::new_v4());
                let staged = self.path.with_file_name(staged);
                tokio::fs::write(&staged, bytes).await?;
                tokio::fs::rename(&staged, &self.path).await?;
            }
        }
        Ok(true)
    }
}

/// The bytes of the file `path`, or `None` when there is no such file.
async fn bytes_of(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The text of the report `file`, if `copy` holds the same, and `None` when
/// there is no `copy`. Both are in the folder of item `name`.
///
/// # Errors
/// As [`keep_copy`].
async fn copied(
    root: &Path,
    name: &ResearchName,
    file: &str,
    copy: &str,
) -> Result<Option<String>, RecipeError> {
    let folder = ResearchIo::item_dir(root, name);
    let failed = |e: std::io::Error| ResearchError::from(ResearchIoError::Io(e));
    let Some(there) = bytes_of(&folder.join(copy)).await.map_err(failed)? else {
        return Ok(None);
    };
    let report = report_text(root, name, file).await?;
    if there == report.as_bytes() {
        return Ok(Some(report));
    }
    Err(RecipeError::Snapshot {
        file: copy.to_string(),
        reason: format!("it exists already, and {COPY} is never overwritten"),
    })
}

/// What a copy is, in an error.
const COPY: &str = "the copy of a report";

/// The text of the report `file` of item `name`.
///
/// # Errors
/// [`RecipeError::Io`] when it cannot be read.
pub(super) async fn report_text(
    root: &Path,
    name: &ResearchName,
    file: &str,
) -> Result<String, RecipeError> {
    let path = ResearchIo::item_dir(root, name).join(file);
    let text = ResearchIo::read_file(path).await;
    Ok(text.map_err(ResearchError::from)?)
}

/// Copy the report `file` to `copy`, in the folder of item `name`.
///
/// # Errors
/// [`RecipeError::Snapshot`] when `copy` holds something else, which is left as
/// it is, and [`RecipeError::Io`] when a file cannot be read or written.
pub(super) async fn keep_copy(
    root: &Path,
    name: &ResearchName,
    file: &str,
    copy: &str,
) -> Result<(), RecipeError> {
    if copied(root, name, file, copy).await?.is_some() {
        // Left by a run that was killed.
        return Ok(());
    }
    let report = report_text(root, name, file).await?;
    let path = ResearchIo::item_dir(root, name).join(copy);
    save_new(&path, &report, COPY, || ()).await
}
