//! Places for pages that are fetched at the same time.
//!
//! A caller that reads many pages gives out [`FetchSlots`], one place for each
//! page it wants to read at once. A page that must wait for its site's
//! `Crawl-delay` gives its [`FetchSlot`] back meanwhile, so that pages of other
//! sites go on, and the wait does not count towards the page's time limit.
//!
//! Depends on tokio's semaphore and clock only.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::Instant;

/// The places of one group of fetches.
#[derive(Debug, Clone)]
pub struct FetchSlots {
    places: Arc<Semaphore>,
}

impl FetchSlots {
    /// Places for `count` pages at once, at least one.
    #[must_use]
    pub fn new(count: usize) -> Self {
        let count = count.clamp(1, Semaphore::MAX_PERMITS);
        Self {
            places: Arc::new(Semaphore::new(count)),
        }
    }

    /// The slot of one page. It has no place until [`FetchSlot::enter`].
    #[must_use]
    pub fn slot(&self) -> FetchSlot {
        FetchSlot {
            places: self.places.clone(),
            state: Arc::default(),
            changed: Arc::default(),
        }
    }
}

/// A page ran out of its time limit, waits not counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the time limit of the page passed")]
pub struct OutOfTime;

/// The place of one page and the time it has used. Clones share both.
///
/// The clock runs only while the page has a place.
#[derive(Debug, Clone)]
pub struct FetchSlot {
    places: Arc<Semaphore>,
    state: Arc<Mutex<State>>,
    /// The clock started or stopped.
    changed: Arc<Notify>,
}

#[derive(Debug, Default)]
struct State {
    place: Option<OwnedSemaphorePermit>,
    /// Time used until the clock last stopped.
    used: Duration,
    /// When the clock started; `None` while it stands still.
    running: Option<Instant>,
}

impl State {
    fn used(&self) -> Duration {
        self.used + self.running.map_or(Duration::ZERO, |since| since.elapsed())
    }

    fn stop(&mut self) {
        self.used = self.used();
        self.running = None;
    }
}

impl FetchSlot {
    /// A slot that is alone and never waits for a place.
    #[must_use]
    pub fn alone() -> Self {
        FetchSlots::new(1).slot()
    }

    /// Wait for a place and start the clock. Nothing changes when the page has
    /// a place already.
    pub async fn enter(&self) {
        if self.lock().place.is_some() {
            return;
        }
        // The semaphore is never closed, so there is always a place in the end.
        let place = self.places.clone().acquire_owned().await.ok();
        let mut state = self.lock();
        state.place = place;
        state.running = Some(Instant::now());
        drop(state);
        self.changed.notify_one();
    }

    /// Give the place back and stop the clock.
    pub fn leave(&self) {
        let mut state = self.lock();
        state.stop();
        state.place = None;
        drop(state);
        self.changed.notify_one();
    }

    /// Wait for `time` without a place, then take one again.
    pub async fn wait(&self, time: Duration) {
        self.leave();
        tokio::time::sleep(time).await;
        self.enter().await;
    }

    /// Run `work`, which has a time limit of its own, with the clock stopped.
    /// The page keeps its place.
    pub async fn untimed<T>(&self, work: impl Future<Output = T>) -> T {
        let was_running = {
            let mut state = self.lock();
            let was_running = state.running.is_some();
            state.stop();
            was_running
        };
        self.changed.notify_one();
        let done = work.await;
        if was_running {
            self.lock().running = Some(Instant::now());
            self.changed.notify_one();
        }
        done
    }

    /// Run `work` until the clock has gone on for `limit`.
    ///
    /// # Errors
    /// [`OutOfTime`] when it has; `work` is dropped.
    pub async fn bounded<T>(
        &self,
        limit: Duration,
        work: impl Future<Output = T>,
    ) -> Result<T, OutOfTime> {
        let end = self.lock().used().saturating_add(limit);
        let mut work = std::pin::pin!(work);
        loop {
            let left = {
                let state = self.lock();
                state.running.map(|_| end.saturating_sub(state.used()))
            };
            let time_over = async {
                match left {
                    Some(left) => tokio::time::sleep(left).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                done = &mut work => return Ok(done),
                () = self.changed.notified() => {}
                () = time_over => {
                    if self.lock().used() >= end {
                        return Err(OutOfTime);
                    }
                }
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
