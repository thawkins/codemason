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
//! every file the run writes over, so that one that fails or is stopped while
//! writing puts them back.
//!
//! Depends on [`crate::cluster`] for which saved pages are the report's, and on
//! [`crate::source_vault`] for their full texts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use super::render::Origin;
use super::snapshot::{StartedFrom, save_new};
use super::{Edition, parse_day};
use crate::cluster::listed_web_sources;
use crate::document::NO_BODY;
use crate::io::{
    ResearchIo, ResearchIoError, dated_corpa_file_name, dated_research_file_name, dated_stamp,
    is_dated_research_file_name, is_iso_date_component, uncloak_url,
};
use crate::item::ResearchItem;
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
pub struct ReportOnDisk {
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

/// Whether `file` is `RESEARCH-<date>.md` or `REPORT-<date>.md`.
pub(super) fn is_report_file(file: &str) -> bool {
    let copy = file.strip_prefix("REPORT-");
    let copy = copy.and_then(|rest| rest.strip_suffix(".md"));
    is_dated_research_file_name(file) || copy.is_some_and(is_iso_date_component)
}

/// The item's files that a conversion writes over, as they were.
pub(super) struct Before {
    /// Each file with its bytes, or `None` when there was none.
    files: BTreeMap<PathBuf, Option<Vec<u8>>>,
    /// `sources/`, where every file that is not in `files` is new.
    sources: PathBuf,
}

impl Before {
    /// Read the files that writing `item` replaces.
    ///
    /// # Arguments
    /// * `new` - other files the run is about to add to the item's folder.
    ///
    /// # Errors
    /// [`RecipeError::Io`] when one cannot be read.
    pub(super) async fn read(
        root: &Path,
        item: &ResearchItem,
        new: &[PathBuf],
    ) -> Result<Self, RecipeError> {
        let failed = |e: std::io::Error| ResearchError::from(ResearchIoError::Io(e));
        let sources = ResearchIo::sources_dir(root, &item.name);
        let folder = ResearchIo::item_dir(root, &item.name);
        let stamp = dated_stamp(item.created_at);
        let mut paths = files_in(&sources).await.map_err(failed)?;
        paths.push(folder.join(dated_research_file_name(&stamp)));
        paths.push(folder.join(dated_corpa_file_name(&stamp)));
        paths.extend_from_slice(new);
        let mut files = BTreeMap::new();
        for path in paths {
            let bytes = match tokio::fs::read(&path).await {
                Ok(bytes) => Some(bytes),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(failed(e).into()),
            };
            files.insert(path, bytes);
        }
        Ok(Self { files, sources })
    }

    /// Put every file back as it was. One that cannot be is named in the log.
    pub(super) async fn restore(&self) {
        let sources = files_in(&self.sources).await.unwrap_or_else(|e| {
            tracing::warn!(error = %e, "research: the new pages are not taken out");
            Vec::new()
        });
        let added = sources
            .iter()
            .filter(|path| !self.files.contains_key(*path))
            .map(|path| (path, &None));
        for (path, bytes) in self.files.iter().chain(added) {
            if let Err(e) = put_back(path, bytes.as_deref()).await {
                let path = path.display();
                tracing::warn!(%path, error = %e, "research: a file of the report is not restored");
            }
        }
    }
}

/// The files directly in `folder`; none when there is no such folder.
async fn files_in(folder: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut entries = match tokio::fs::read_dir(folder).await {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        if entry.file_type().await?.is_file() {
            files.push(entry.path());
        }
    }
    Ok(files)
}

/// Make the file `path` hold `bytes`, or be gone for `None`.
async fn put_back(path: &Path, bytes: Option<&[u8]>) -> std::io::Result<()> {
    let now = match tokio::fs::read(path).await {
        Ok(now) => Some(now),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    match bytes {
        _ if now.as_deref() == bytes => Ok(()),
        None => tokio::fs::remove_file(path).await,
        Some(bytes) => {
            // In one step, so that a kill meanwhile leaves no half report.
            let staged = path.with_file_name(format!(".RESTORE-{}.tmp", uuid::Uuid::new_v4()));
            tokio::fs::write(&staged, bytes).await?;
            tokio::fs::rename(&staged, path).await
        }
    }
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
    let folder = ResearchIo::item_dir(root, name);
    let report = ResearchIo::read_file(folder.join(file)).await;
    let report = report.map_err(ResearchError::from)?;
    let path = folder.join(copy);
    if let Ok(there) = tokio::fs::read(&path).await
        && there == report.as_bytes()
    {
        // Left by a run that was killed.
        return Ok(());
    }
    save_new(&path, &report, "the copy of a report", || ()).await
}
