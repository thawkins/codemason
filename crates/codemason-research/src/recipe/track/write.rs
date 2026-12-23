//! Writing the files of an edition: the newsletter, the report with its
//! companion and pages, and the snapshot last.
//!
//! A run that makes a tracker of a report writes the copy of the report and its
//! first edition too, and puts every file back when it does not finish.
//!
//! Depends on [`crate::manager`] for the report and the item's write lock.

use std::path::PathBuf;

use super::baseline::{Before, keep_copy, report_text};
use super::snapshot::{save_new, save_snapshot_then, snapshot_text};
use super::{Snapshot, save_snapshot, snapshot_path, update_path};
use crate::document::AssembledDocument;
use crate::io::{ResearchIo, ResearchIoError};
use crate::item::ResearchItem;
use crate::manager::{ResearchError, ResearchManager};
use crate::recipe::model::{RecipeError, RecipeModel};
use crate::status::ResearchStatus;

/// The files of an edition, ready to be written.
pub(super) struct EditionFiles {
    pub(super) manager: ResearchManager,
    /// Tells whether the run is stopped.
    pub(super) model: RecipeModel,
    pub(super) item: ResearchItem,
    /// The report, which is the current view, and its companion.
    pub(super) document: AssembledDocument,
    /// `None` for a first edition.
    pub(super) newsletter: Option<String>,
    pub(super) snapshot: Snapshot,
}

impl EditionFiles {
    /// Write the newsletter, then the report and its companion, and the snapshot
    /// last. Returns the report and where the newsletter is.
    pub(super) async fn write(&self) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        let (root, name) = (self.manager.root(), &self.item.name);
        let mut newsletter = Unfinished(None);
        if let Some(text) = &self.newsletter {
            let path = update_path(root, name, &self.snapshot.edition);
            let placed = path.clone();
            let placed = move || Unfinished(Some(placed));
            newsletter = save_new(&path, text, "a newsletter", placed).await?;
        }
        self.manager
            .write_assembled(&self.item, &self.document)
            .await?;
        self.model.unless_cancelled(async {}).await?;
        // The newsletter stays from the moment the snapshot is there, which is one
        // step even for a run that is stopped. Without a snapshot it goes.
        let keep = move || newsletter.0.take();
        let path = save_snapshot_then(root, name, &self.snapshot, keep).await?;
        Ok((self.document.clone(), path))
    }
}

/// What a run writes besides its edition when it makes a tracker of a report.
pub(super) struct Conversion {
    /// The edition that the report becomes, unless it is saved already.
    pub(super) first: Option<Snapshot>,
    /// The report's file and the name of its copy, when it is written over.
    pub(super) copy: Option<(String, String)>,
}

impl Conversion {
    /// Write the copy, the report's edition and then `files`. When that fails or
    /// the run is stopped, every file is put back: the item is a report until
    /// the new edition is finished.
    ///
    /// A stop drops the caller at once, so the work is done in a task of its
    /// own. That holds the item's write lock, and the session waits for it
    /// before it ends a stopped run.
    pub(super) async fn write(
        self,
        mut files: EditionFiles,
    ) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        // Written as finished: a run stopped at the very end has nobody left to
        // mark the tracker as complete.
        files.item.status = ResearchStatus::Complete;
        let lock = files.manager.item_write_lock(&files.item.name);
        let lock = lock.lock_owned().await;
        let task = tokio::spawn(async move {
            let _lock = lock;
            let name = &files.item.name;
            let before = Before::read(self.all_files(&files).await?).await?;
            let written = self.write_all(&files).await;
            if written.is_err() {
                before.restore().await;
                if let Err(e) = files.manager.refresh_index_entry(name).await {
                    tracing::warn!(error = %e, "research: the index is not up to date");
                }
            }
            written
        });
        task.await
            .unwrap_or_else(|e| Err(ResearchError::from(ResearchIoError::Io(e.into())).into()))
    }

    /// Every file that [`Self::write_all`] leaves behind when it fails, with its
    /// text. The newsletter and the new edition's snapshot see to themselves.
    async fn all_files(&self, files: &EditionFiles) -> Result<Vec<(PathBuf, String)>, RecipeError> {
        let (root, item) = (files.manager.root(), &files.item);
        let mut all = files
            .manager
            .document_files(item, &files.document, item.created_at);
        if let Some((report, copy)) = &self.copy {
            let path = ResearchIo::item_dir(root, &item.name).join(copy);
            all.push((path, report_text(root, &item.name, report).await?));
        }
        if let Some(first) = &self.first {
            let path = snapshot_path(root, &item.name, &first.edition);
            all.push((path, snapshot_text(first)?));
        }
        Ok(all)
    }

    async fn write_all(
        &self,
        files: &EditionFiles,
    ) -> Result<(AssembledDocument, Option<PathBuf>), RecipeError> {
        let (root, name) = (files.manager.root(), &files.item.name);
        if let Some((report, copy)) = &self.copy {
            keep_copy(root, name, report, copy).await?;
        }
        if let Some(first) = &self.first {
            save_snapshot(root, name, first).await?;
        }
        files.write().await
    }
}

/// The newsletter of an edition that is not finished. It is removed when the
/// run fails or is stopped, unless the path is taken out first.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(path) = &self.0
            && let Err(e) = std::fs::remove_file(path)
        {
            // The next run then takes the next number.
            tracing::warn!(error = %e, "research: an unfinished newsletter stays");
        }
    }
}
