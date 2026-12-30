//! What a processor keeps about its running `/loop`s beside their state: that
//! they are stored, the requests to pause them, and their heartbeat.
//!
//! A loop is in the database (`session_loops`) from its start until its end, so
//! that it survives a restart. The database is shared by several codemason
//! processes; the token here says which of them runs a loop. One that finds its
//! loop with another owner, for example after the machine slept, stops it
//! without writing.
//!
//! Dependencies: [`Storage`] for the rows, `tokio` for the heartbeat.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use anyhow::Result;
use chrono::Utc;
use codemason_storage::snapshot::Snapshot;

use crate::session::AbortOnDrop;
use crate::session::loop_capture::{self, LoopCapture};
use crate::session::loop_files::{LoopFiles, within};
use crate::storage::{LoopCounts, RunOwner, SavedLoop, Storage};

/// How often a running loop says that it is alive.
const BEAT: Duration = Duration::from_secs(10);
/// How long to wait before the row of an ended loop is removed again.
const RETRY: Duration = Duration::from_secs(2);
/// A running loop that was silent for longer has lost its process.
const STALE_MS: i64 = 60_000;
/// After a longer break between two looks for silent loops, this process may not have
/// run for a while, as when the computer slept: then the others were silent for that
/// reason too. An idle window also looks rarely.
const LOOK_GAP_MS: i64 = 30_000;
/// How long the others then have to report again: more than one [`BEAT`].
const WAKE_GRACE_MS: i64 = 20_000;

/// Why a loop is paused: the user asked for it.
pub const PAUSED_BY_USER: &str = "paused by you";
/// Why a loop is paused: its process is gone.
pub const PAUSED_BY_CRASH: &str = "codemason stopped unexpectedly";
/// Why a loop is paused: the app was closed.
pub const PAUSED_BY_QUIT: &str = "codemason was closed";
/// Why a loop stops here: it has another owner.
pub const TAKEN_OVER: &str = "another codemason process has taken it over";

/// The heartbeats before this, in epoch milliseconds, are too old: their loops
/// have lost their process.
#[must_use]
pub fn stale_before_ms() -> i64 {
    stale_before(Utc::now().timestamp_millis())
}

/// [`stale_before_ms`] at `now_ms`.
pub(crate) const fn stale_before(now_ms: i64) -> i64 {
    now_ms - STALE_MS
}

/// The looks for loops that have lost their process.
#[derive(Debug, Clone, Copy)]
struct Looks {
    /// When the last one was, in epoch milliseconds.
    last_ms: i64,
    /// The last break between two looks, while it still counts.
    gap: Option<Gap>,
}

/// A break between two looks.
#[derive(Debug, Clone, Copy)]
struct Gap {
    /// When it ended, in epoch milliseconds.
    end_ms: i64,
    /// The heartbeats before this were too old already when it began.
    stale_before_ms: i64,
}

/// The running loops of one processor that are in the database.
#[derive(Default)]
pub struct LoopStore {
    /// Names this processor as the owner of its loops.
    token: OnceLock<String>,
    /// The requests to pause a loop, with the reason, by session.
    pauses: parking_lot::Mutex<HashMap<String, String>>,
    /// The stored loops by session, each with its heartbeat.
    beats: parking_lot::Mutex<HashMap<String, AbortOnDrop>>,
    /// Where the files from before a loop are stored. Until it is set they are
    /// in memory only.
    capture_dir: OnceLock<PathBuf>,
    /// The sessions whose files this processor knows to be stored. Others in their
    /// place are of a later loop.
    stored_captures: parking_lot::Mutex<HashSet<String>>,
    /// What the offer to roll back a resumed loop says, by session.
    notes: parking_lot::Mutex<HashMap<String, &'static str>>,
    /// What is known of the files of a loop, by session.
    files: parking_lot::Mutex<HashMap<String, LoopFiles>>,
    /// Why the last goal check of a running loop said no, by session.
    last_checks: parking_lot::Mutex<HashMap<String, String>>,
    /// The ended loops whose row could not be removed yet, by session.
    ending: parking_lot::Mutex<HashMap<String, AbortOnDrop>>,
    /// The looks for the silent loops of other processes; `None` before the first.
    looks: parking_lot::Mutex<Option<Looks>>,
    /// Set when the app closes: what stops from now on was paused by that.
    is_closing: AtomicBool,
}

impl std::fmt::Debug for LoopStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopStore")
            .field("token", &self.token())
            .field("pauses", &self.pauses)
            .field("capture_dir", &self.capture_dir)
            .finish_non_exhaustive()
    }
}

/// Runs blocking storage work off the async runtime.
async fn blocking<T: Send + 'static>(
    storage: &Arc<Storage>,
    f: impl FnOnce(&Storage) -> Result<T> + Send + 'static,
) -> Result<T> {
    let storage = Arc::clone(storage);
    tokio::task::spawn_blocking(move || f(&storage))
        .await
        .map_err(|e| anyhow::anyhow!("storage task panicked: {e}"))?
}

/// What is recorded of the files of the loop of `session_id`.
fn read_files(storage: &Storage, session_id: &str) -> Option<LoopFiles> {
    let record = storage.loop_files(session_id).and_then(|record| {
        let record = record.map(|record| serde_json::from_str(&record));
        Ok(record.transpose()?)
    });
    record.unwrap_or_else(|e| {
        tracing::warn!(session_id, error = %e, "the record of the loop's files was not read");
        None
    })
}

/// `files` as they are stored.
fn to_json(files: &LoopFiles) -> Result<String> {
    Ok(serde_json::to_string(files)?)
}

/// Records `files` for the loop of `session_id`. When that fails, the older record
/// stays.
fn write_files(storage: &Storage, session_id: &str, files: &LoopFiles) {
    if let Err(e) = to_json(files).and_then(|record| storage.set_loop_files(session_id, &record)) {
        tracing::warn!(session_id, error = %e, "the files of the loop were not recorded");
    }
}

/// The owner `token`, now.
fn owner(token: &str) -> RunOwner<'_> {
    RunOwner {
        token,
        now_ms: Utc::now().timestamp_millis(),
        stale_before_ms: stale_before_ms(),
    }
}

impl LoopStore {
    /// The name of this processor as an owner.
    fn token(&self) -> &str {
        self.token
            .get_or_init(|| uuid::Uuid::new_v4().to_string())
            .as_str()
    }

    /// Store the files from before each loop in `dir`. Only the first call has an
    /// effect.
    pub fn set_capture_dir(&self, dir: PathBuf) {
        self.capture_dir.get_or_init(|| dir);
    }

    /// Stores the files from before the loop of `session_id`. When that fails,
    /// none are stored: older ones would not be those of this loop.
    pub(crate) async fn save_capture(&self, session_id: &str, capture: LoopCapture) {
        let saved = self
            .with_captures(session_id, move |dir, id| {
                loop_capture::save_capture(dir, id, &capture)
                    .inspect_err(|_| drop(loop_capture::remove_capture(dir, id)))
            })
            .await;
        let mut stored = self.stored_captures.lock();
        if saved.is_some() {
            stored.insert(session_id.to_string());
        } else {
            stored.remove(session_id);
        }
    }

    /// The files from before the loop of `session_id`: the stored ones, which
    /// another process may have written, or `in_memory` when there are none or they
    /// cannot be read.
    ///
    /// # Returns
    ///
    /// `None` when there are none, or when their offer was answered.
    pub(crate) async fn newest_capture(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
        in_memory: Option<LoopCapture>,
    ) -> Option<LoopCapture> {
        let in_memory = match in_memory {
            Some(capture) if self.is_answered(storage, session_id, &capture).await => None,
            in_memory => in_memory,
        };
        let load = loop_capture::load_capture;
        let loaded = self.with_captures(session_id, load).await;
        let mut known = self.stored_captures.lock();
        let was_stored = known.contains(session_id);
        match loaded {
            Some(Some(stored))
                if was_stored || stored.snapshot.is_some() || in_memory.is_none() =>
            {
                known.insert(session_id.to_string());
                Some(stored)
            }
            _ => in_memory,
        }
    }

    /// Whether the offer to go back to `capture` was answered, here or in another
    /// process. When the database cannot say, it was not.
    pub(crate) async fn is_answered(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
        capture: &LoopCapture,
    ) -> bool {
        let Some(snapshot) = &capture.snapshot else {
            return false;
        };
        let id = session_id.to_string();
        let answered = blocking(storage, move |storage| storage.answered_loop_offer(&id)).await;
        let answered = answered.inspect_err(|e| {
            tracing::warn!(session_id, error = %e, "the answered loop offer was not read");
        });
        // INTENTIONAL: logged above; the offer then stays open.
        answered.ok().flatten().as_ref() == Some(&snapshot.id)
    }

    /// Stores that the offer to go back to `capture` was answered, and removes the
    /// stored files.
    pub(crate) async fn answer(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
        capture: Option<LoopCapture>,
    ) {
        if let Some(snapshot) = capture.and_then(|capture| capture.snapshot) {
            let id = session_id.to_string();
            let answer = move |storage: &Storage| storage.answer_loop_offer(&id, &snapshot.id);
            if let Err(e) = blocking(storage, answer).await {
                tracing::warn!(session_id, error = %e, "the answer to a loop offer was not stored");
            }
        }
        self.files.lock().remove(session_id);
        self.remove_capture(session_id).await;
    }

    /// Records the files as the loop of `session_id` leaves them. It blocks.
    ///
    /// # Returns
    ///
    /// The record. An error is logged; the next one that needs it then does not
    /// know who changed what.
    ///
    /// # Arguments
    ///
    /// * `known` - from [`Self::known_files`].
    pub(super) fn leave_files(
        storage: &Storage,
        session_id: &str,
        snapshot: &Snapshot,
        known: Option<LoopFiles>,
    ) -> LoopFiles {
        let record = LoopFiles::left(snapshot, known);
        write_files(storage, session_id, &record);
        record
    }

    /// Finds out which files others changed since [`Self::leave_files`], and
    /// records that the loop runs. It blocks.
    pub(super) fn find_files(
        storage: &Storage,
        session_id: &str,
        snapshot: &Snapshot,
    ) -> LoopFiles {
        let record = LoopFiles::found(snapshot, read_files(storage, session_id));
        write_files(storage, session_id, &record);
        record
    }

    /// [`Self::leave_files`] when the app closes. It does not wait longer than
    /// `limit` for slow files: then there is no record, and it is not known who
    /// changed what.
    pub(crate) fn leave_files_on_quit(
        &self,
        storage: &Storage,
        session_id: &str,
        snapshot: Snapshot,
        limit: Duration,
    ) {
        let known = self.known_files(storage, session_id);
        let Some(record) = within(limit, move || LoopFiles::left(&snapshot, known)) else {
            tracing::warn!(session_id, "the files of the loop were not read in time");
            return;
        };
        write_files(storage, session_id, &record);
        self.keep_files(session_id, record);
    }

    /// What is known of the files: kept here, or else in the database.
    pub(super) fn known_files(&self, storage: &Storage, session_id: &str) -> Option<LoopFiles> {
        let kept = self.files.lock().get(session_id).cloned();
        kept.or_else(|| read_files(storage, session_id))
    }

    /// Whether the app closes, and [`Self::leave_files_on_quit`] has recorded the
    /// files of the loop of `session_id`.
    pub(crate) fn has_left_on_quit(&self, session_id: &str) -> bool {
        let files = self.files.lock();
        self.is_closing.load(Ordering::Relaxed)
            && files.get(session_id).is_some_and(LoopFiles::is_left)
    }

    /// Records the files once more, with what the loop wrote after
    /// [`Self::leave_files_on_quit`]. A record that another process has stored
    /// since then stays: the loop goes on there. It blocks.
    pub(crate) fn leave_files_again(&self, storage: &Storage, id: &str, snapshot: &Snapshot) {
        let Some(earlier) = self.files.lock().get(id).cloned() else {
            return;
        };
        let record = LoopFiles::left(snapshot, Some(earlier.clone()));
        let replace = || {
            let (earlier, record) = (to_json(&earlier)?, to_json(&record)?);
            storage.replace_loop_files(id, &earlier, &record)
        };
        match replace() {
            Ok(true) => self.keep_files(id, record),
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(session_id = id, error = %e, "the files of the loop were not recorded");
            }
        }
    }

    /// Keeps what is known of the files, for when the database fails.
    pub(super) fn keep_files(&self, session_id: &str, files: LoopFiles) {
        self.files.lock().insert(session_id.to_string(), files);
    }

    /// Whether the loop of `session_id` has another owner by now, although it is
    /// stored as one that runs here. When the database cannot say, it has not.
    pub(crate) async fn is_lost(&self, storage: &Arc<Storage>, session_id: &str) -> bool {
        let beat = |storage: &Storage, id: &str, token: &str| storage.beat_loop(id, owner(token));
        self.has(session_id) && !self.write(storage, session_id, beat).await
    }

    /// [`Self::is_lost`], blocking.
    pub(crate) fn is_lost_now(&self, storage: &Storage, session_id: &str) -> bool {
        // no-error-ok: when the database cannot say, it is not lost.
        self.has(session_id)
            && matches!(
                storage.beat_loop(session_id, owner(self.token())),
                Ok(false)
            )
    }

    /// Sets what the offer to roll back says from now on.
    pub(crate) fn set_note(&self, session_id: &str, note: Option<&'static str>) {
        let mut notes = self.notes.lock();
        match note {
            Some(note) => notes.insert(session_id.to_string(), note),
            None => notes.remove(session_id),
        };
    }

    /// What the offer to roll back says.
    pub(crate) fn note(&self, session_id: &str) -> Option<&'static str> {
        self.notes.lock().get(session_id).copied()
    }

    /// Removes the stored files from before the loop of `session_id`.
    pub(crate) async fn remove_capture(&self, session_id: &str) {
        self.stored_captures.lock().remove(session_id);
        self.with_captures(session_id, loop_capture::remove_capture)
            .await;
    }

    /// Runs `f` on the directory of the captures, if there is one.
    ///
    /// # Returns
    ///
    /// `None` without a directory, and for an error, which is logged.
    async fn with_captures<T: Send + 'static>(
        &self,
        session_id: &str,
        f: impl FnOnce(&std::path::Path, &str) -> Result<T> + Send + 'static,
    ) -> Option<T> {
        let dir = self.capture_dir.get()?.clone();
        let id = session_id.to_string();
        let done = tokio::task::spawn_blocking(move || f(&dir, &id)).await;
        let done = done.map_err(anyhow::Error::from).flatten();
        done.inspect_err(|e| {
            tracing::warn!(
                session_id,
                error = format!("{e:#}"),
                "the files from before the loop"
            );
        })
        .ok()
    }

    /// Forgets a session that was deleted, with its files. Its row went with it.
    pub fn forget_session(&self, session_id: &str) {
        self.forget(session_id);
        self.set_note(session_id, None);
        self.files.lock().remove(session_id);
        self.stored_captures.lock().remove(session_id);
        let removed = self
            .capture_dir
            .get()
            .map(|dir| loop_capture::remove_capture(dir, session_id));
        if let Some(Err(e)) = removed {
            tracing::warn!(
                session_id,
                error = format!("{e:#}"),
                "loop files not removed"
            );
        }
    }

    /// Removes the stored files that no loop needs. It blocks.
    ///
    /// # Errors
    ///
    /// Returns an error when the loops or the directory cannot be read.
    pub fn sweep_captures(&self, storage: &Storage) -> Result<usize> {
        let Some(dir) = self.capture_dir.get() else {
            return Ok(0);
        };
        let keep = storage.sessions_with_loops()?;
        loop_capture::sweep_captures(dir, &keep, std::time::SystemTime::now())
    }

    /// Whether the loop of `session_id` runs here and is in the database.
    pub(crate) fn has(&self, session_id: &str) -> bool {
        self.beats.lock().contains_key(session_id)
    }

    /// Asks for a pause; the loop takes the request at its next safe point.
    pub(crate) fn request_pause(&self, session_id: &str, reason: &str) {
        let mut pauses = self.pauses.lock();
        pauses.insert(session_id.to_string(), reason.to_string());
    }

    /// Takes the request to pause the loop of `session_id` back, if there is one.
    ///
    /// # Returns
    ///
    /// Its reason.
    pub(crate) fn take_pause(&self, session_id: &str) -> Option<String> {
        self.pauses.lock().remove(session_id)
    }

    /// Stores a loop that starts, in place of one that this processor ran in the
    /// session.
    ///
    /// # Returns
    ///
    /// `false` when the session has another one.
    pub(crate) async fn begin(&self, storage: &Arc<Storage>, run: SavedLoop) -> Result<bool> {
        self.forget(&run.session_id);
        self.ending.lock().remove(&run.session_id);
        let token = self.token().to_string();
        blocking(storage, move |storage| {
            storage.end_loop(&run.session_id, &token)?;
            storage.begin_loop(&run, owner(&token))
        })
        .await
    }

    /// Takes the paused loop of a session for this processor.
    ///
    /// # Returns
    ///
    /// `None` when there is none.
    pub(crate) async fn claim(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
    ) -> Result<Option<SavedLoop>> {
        let (id, token) = (session_id.to_string(), self.token().to_string());
        blocking(storage, move |storage| {
            storage.claim_paused_loop(&id, owner(&token))
        })
        .await
    }

    /// Stores that a loop is paused because the app closes. It blocks.
    pub(crate) fn pause_on_quit(&self, storage: &Storage, session_id: &str) {
        self.is_closing.store(true, Ordering::Relaxed);
        if let Err(e) = storage.pause_loop(session_id, self.token(), PAUSED_BY_QUIT) {
            tracing::warn!(session_id, error = %e, "the loop could not be paused");
        }
    }

    /// Why a loop is not this processor's any more.
    pub(crate) fn why_lost(&self) -> &'static str {
        if self.is_closing.load(Ordering::Relaxed) {
            PAUSED_BY_QUIT
        } else {
            TAKEN_OVER
        }
    }

    /// Reports from now on that the loop is alive, until [`Self::forget`].
    ///
    /// # Arguments
    ///
    /// * `storage` - the database.
    /// * `session_id` - the session of the loop, which is stored.
    /// * `stop` - raised when the loop has another owner.
    pub(crate) fn beat(&self, storage: &Arc<Storage>, session_id: &str, stop: Arc<AtomicBool>) {
        let (storage, id) = (Arc::clone(storage), session_id.to_string());
        let token = self.token().to_string();
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(BEAT).await;
                let (session, token) = (id.clone(), token.clone());
                let beat = move |storage: &Storage| storage.beat_loop(&session, owner(&token));
                match blocking(&storage, beat).await {
                    Ok(true) => {}
                    Ok(false) => return stop.store(true, Ordering::Relaxed),
                    Err(e) => tracing::warn!(session_id = %id, error = %e, "loop heartbeat failed"),
                }
            }
        });
        let mut beats = self.beats.lock();
        beats.insert(session_id.to_string(), AbortOnDrop(task));
    }

    /// Reports that every loop that is stored here is alive, now. It blocks.
    pub(crate) fn beat_all(&self, storage: &Storage) -> Result<()> {
        let running: Vec<String> = self.beats.lock().keys().cloned().collect();
        for session_id in &running {
            // One that has another owner by now finds that out at its own beat.
            storage.beat_loop(session_id, owner(self.token()))?;
        }
        Ok(())
    }

    /// Notes a look for silent loops at `now_ms`, in epoch milliseconds.
    ///
    /// After a break in the looks, and for [`WAKE_GRACE_MS`] from then on, only the
    /// loops count that were silent for too long before it. So a loop that really has
    /// lost its process is found by the second look, however rare they are.
    ///
    /// # Returns
    ///
    /// The loops with a heartbeat before this have lost their process.
    pub(crate) fn note_look(&self, now_ms: i64) -> i64 {
        let mut looks = self.looks.lock();
        let gap = looks.and_then(|before| {
            if now_ms - before.last_ms > LOOK_GAP_MS {
                Some(Gap {
                    end_ms: now_ms,
                    stale_before_ms: stale_before(before.last_ms),
                })
            } else {
                let counts = |gap: &Gap| (0..WAKE_GRACE_MS).contains(&(now_ms - gap.end_ms));
                before.gap.filter(counts)
            }
        });
        *looks = Some(Looks {
            last_ms: now_ms,
            gap,
        });
        gap.map_or_else(|| stale_before(now_ms), |gap| gap.stale_before_ms)
    }

    /// Stops the heartbeat; the loop is over here, or paused.
    pub(crate) fn forget(&self, session_id: &str) {
        self.beats.lock().remove(session_id);
        self.pauses.lock().remove(session_id);
        self.last_checks.lock().remove(session_id);
    }

    /// Remembers why a goal check found the goal of a running loop not met.
    pub(crate) fn set_last_check(&self, session_id: &str, reason: &str) {
        let mut last_checks = self.last_checks.lock();
        last_checks.insert(session_id.to_string(), reason.to_string());
    }

    /// See [`Self::set_last_check`].
    pub(crate) fn last_check(&self, session_id: &str) -> Option<String> {
        self.last_checks.lock().get(session_id).cloned()
    }

    /// Stores how far a loop has come. A write that fails is logged: the work
    /// matters more than the record.
    ///
    /// # Returns
    ///
    /// `false` when the loop has another owner.
    pub(crate) async fn save(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
        counts: LoopCounts,
        last_check: Option<&str>,
    ) -> bool {
        let last_check = last_check.map(str::to_string);
        self.write(storage, session_id, move |storage, id, token| {
            storage.save_loop_counts(id, token, counts, last_check.as_deref())
        })
        .await
    }

    /// Stores that a loop is paused; see [`Self::save`].
    pub(crate) async fn pause(&self, storage: &Arc<Storage>, id: &str, reason: &str) -> bool {
        let reason = reason.to_string();
        self.write(storage, id, move |storage, id, token| {
            storage.pause_loop(id, token, &reason)
        })
        .await
    }

    /// Removes a loop that has ended; see [`Self::save`]. When that fails it is
    /// tried again until it succeeds: a row that stays would come back as a paused
    /// loop.
    pub(crate) async fn end(&self, storage: &Arc<Storage>, session_id: &str) -> bool {
        let (id, token) = (session_id.to_string(), self.token().to_string());
        let end = move |storage: &Storage| storage.end_loop(&id, &token);
        match blocking(storage, end.clone()).await {
            Ok(was_here) => return was_here,
            Err(e) => tracing::warn!(session_id, error = %e, "the ended loop is still stored"),
        }
        let storage = Arc::clone(storage);
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(RETRY).await;
                if blocking(&storage, end.clone()).await.is_ok() {
                    return;
                }
            }
        });
        let mut ending = self.ending.lock();
        ending.insert(session_id.to_string(), AbortOnDrop(task));
        true
    }

    /// Runs one write as the owner; one that fails counts as done.
    async fn write(
        &self,
        storage: &Arc<Storage>,
        session_id: &str,
        f: impl FnOnce(&Storage, &str, &str) -> Result<bool> + Send + 'static,
    ) -> bool {
        let (id, token) = (session_id.to_string(), self.token().to_string());
        let written = blocking(storage, move |storage| f(storage, &id, &token)).await;
        written.unwrap_or_else(|e| {
            tracing::warn!(session_id = %session_id, error = %e, "the loop could not be stored");
            true
        })
    }
}
