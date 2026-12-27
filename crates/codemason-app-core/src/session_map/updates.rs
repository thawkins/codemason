//! When the session map reads the sessions: at the rate a person has chosen,
//! at once after what they do on the map, and never by itself while it is
//! paused.
//!
//! The frontend tells the time, so that it alone decides when a frame is drawn.
//!
//! Dependencies: the parent module for [`snapshot`], `codemason-storage` for the
//! chosen rate and `codemason-agent` for the time of the last forge refresh.

use std::sync::Arc;
use std::time::{Duration, Instant};

use codemason_agent::autofix::WatcherHeartbeat;
use codemason_storage::Storage;

use super::{Filters, MapEvent, SessionMapState, snapshot};
use crate::app::App;
use crate::sessions_sidebar_state::display_title;

/// The rates a person can choose, in seconds.
pub const UPDATE_RATES: [u64; 5] = [1, 2, 5, 10, 30];

/// The rate until one is chosen, in seconds.
const DEFAULT_RATE: u64 = 2;

/// The setting that keeps the chosen rate.
const RATE_KEY: &str = "session_map_update_secs";

/// The chosen rate in `storage`; [`DEFAULT_RATE`] for none or a wrong one.
fn stored_rate(storage: &Storage) -> u64 {
    let stored = storage.get_setting(RATE_KEY).unwrap_or_else(|e| {
        tracing::warn!(error = %e, "session map: rate not read");
        None
    });
    stored
        .and_then(|text| text.parse().ok())
        .filter(|secs| UPDATE_RATES.contains(secs))
        .unwrap_or(DEFAULT_RATE)
}

impl SessionMapState {
    /// The state of a map that has read nothing yet.
    ///
    /// # Arguments
    ///
    /// * `storage` - for the chosen rate, which is read here only.
    pub(crate) fn new(storage: &Storage) -> Self {
        Self {
            update_secs: stored_rate(storage),
            ..Self::default()
        }
    }

    /// How often the map reads the sessions, in seconds: one of
    /// [`UPDATE_RATES`].
    #[must_use]
    pub const fn update_secs(&self) -> u64 {
        self.update_secs
    }

    /// When the next update is due.
    ///
    /// # Returns
    ///
    /// `None` while the map is paused or has read nothing yet.
    #[must_use]
    pub fn next_update(&self) -> Option<Instant> {
        let read_at = self.read_at.filter(|_| !self.is_paused)?;
        Some(read_at + Duration::from_secs(self.update_secs))
    }
}

impl App {
    /// Reads the sessions for the map if that is due at `now`. A map that has
    /// read nothing yet is due, also a paused one.
    ///
    /// # Arguments
    ///
    /// * `now` - the time of the frame.
    pub fn update_session_map(&mut self, now: Instant) {
        let map = &self.session_map;
        if map.snapshot.is_none() || map.next_update().is_some_and(|due| due <= now) {
            self.read_session_map(now);
        }
    }

    /// Reads the sessions for the map now, whatever its rate and also while it
    /// is paused: what a person has just done has to show.
    ///
    /// # Arguments
    ///
    /// * `now` - the time of the frame.
    pub fn read_session_map(&mut self, now: Instant) {
        // Another process can have decided, or started a run.
        self.read_waiting_runs();
        let map = snapshot(self, self.session_map.filters);
        self.session_map.requests_checked = WatcherHeartbeat::load(&self.storage)
            .and_then(|beat| chrono::DateTime::parse_from_rfc3339(&beat.last_tick_at).ok())
            .map(|at| at.with_timezone(&chrono::Utc));
        self.session_map.keep_wait_starts(&map);
        self.session_map.snapshot = Some(Arc::new(map));
        self.session_map.read_at = Some(now);
    }

    /// Chooses which groups of sessions the map shows.
    ///
    /// # Arguments
    ///
    /// * `filters` - the groups.
    /// * `now` - the time of the frame.
    pub fn filter_session_map(&mut self, filters: Filters, now: Instant) {
        self.session_map.filters = filters;
        self.read_session_map(now);
    }

    /// Chooses how often the map reads the sessions, and remembers it. If that
    /// cannot be stored, it holds until the app is closed and the status line
    /// says why.
    ///
    /// # Arguments
    ///
    /// * `secs` - one of [`UPDATE_RATES`]; another number is ignored.
    pub fn set_session_map_rate(&mut self, secs: u64) {
        if !UPDATE_RATES.contains(&secs) {
            return;
        }
        self.session_map.update_secs = secs;
        if let Err(e) = self.storage.set_setting(RATE_KEY, &secs.to_string()) {
            tracing::warn!(error = %e, "session map: rate not stored");
            self.status = format!("[warn] Update rate not remembered: {e}");
        }
    }

    /// The title of session `id` as the sidebar shows it, whether or not the
    /// session is on the map.
    ///
    /// # Arguments
    ///
    /// * `id` - the session.
    ///
    /// # Returns
    ///
    /// The title; one made from the id for a session the sidebar does not list.
    #[must_use]
    pub fn map_session_title(&self, id: &str) -> String {
        let mut rows = self.sidebar.groups.iter().flat_map(|group| &group.sessions);
        let row = rows.find(|row| row.id == id);
        display_title(id, row.map_or("", |row| &row.title))
    }

    /// What `event` is about, in the words of its line in the `Events` strip.
    ///
    /// # Arguments
    ///
    /// * `event` - the event.
    ///
    /// # Returns
    ///
    /// `#43 Title` for one about a request, else the title of its session.
    #[must_use]
    pub fn map_event_subject(&self, event: &MapEvent) -> String {
        let Some((host, repo, number)) = &event.request else {
            return self.map_session_title(&event.session_id);
        };
        let history = self.sidebar.request_history.get(&event.session_id);
        let request = history.into_iter().flatten().find(|request| {
            (&request.host, &request.repo, &request.number) == (host, repo, number)
        });
        match request {
            Some(request) => format!("#{number} {}", request.title),
            None => format!("#{number}"),
        }
    }
}
