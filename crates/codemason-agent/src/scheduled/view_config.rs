//! The launch config for a view that reads them every second.
//!
//! The cache of [`SessionProcessor::load_config_cached`] does not work while
//! `CODEMASON_CONFIG` or `CODEMASON_CONFIG_CONTENT` is set: each call then reads
//! the files, and logs a broken one. Then the result of a load is kept here
//! until something that a load reads has changed. Without them that cache is
//! used, which keeps a failed load too.
//!
//! Either way a failed load is made again after a while: its cause may go
//! without changing a file.
//!
//! Depends on `codemason-config` for the config and the places of its files.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use codemason_config::Config;
use parking_lot::Mutex;

use crate::session::processor::SessionProcessor;

/// What a load of the config reads.
#[derive(Debug, PartialEq, Eq)]
struct Inputs {
    /// The files that may contribute, each with its time and length, or `None`
    /// while it cannot be read.
    files: Vec<(PathBuf, Option<(SystemTime, u64)>)>,
    /// The config that is given in the environment.
    content: Option<OsString>,
}

impl Inputs {
    /// The inputs as they are now, or `None` when no variable is set and the
    /// cache of the processor works.
    fn now() -> Option<Self> {
        let named = std::env::var_os("CODEMASON_CONFIG");
        let content = std::env::var_os("CODEMASON_CONFIG_CONTENT");
        if named.is_none() && content.is_none() {
            return None;
        }
        let project = PathBuf::from(".codemason").join("codemason.json");
        let files = [
            Config::global_config_path(),
            Some(std::path::absolute(&project).unwrap_or(project)),
            named.map(PathBuf::from),
        ];
        let stamped = files.into_iter().flatten().map(|path| {
            let read = std::fs::metadata(&path).ok();
            let stamp = read.and_then(|file| Some((file.modified().ok()?, file.len())));
            (path, stamp)
        });
        Some(Self {
            files: stamped.collect(),
            content,
        })
    }
}

/// A load of the launch config.
struct Loaded {
    /// What it read.
    from: Inputs,
    config: Arc<Config>,
    /// When it was made, if it failed and `config` is only the fallback.
    failed_at: Option<Instant>,
}

/// The launch config as last loaded.
#[derive(Default)]
pub(super) struct ViewConfig {
    /// The last load while a variable is set.
    named: Mutex<Option<Loaded>>,
    /// Since when the cache of the processor holds a failed load.
    cache_failed_at: Mutex<Option<Instant>>,
}

impl ViewConfig {
    /// The config that `processor` works with now. A load that failed is made
    /// again once it is `retry_after` old.
    pub(super) fn read(&self, processor: &SessionProcessor, retry_after: Duration) -> Arc<Config> {
        // Taken before the load: a change during it is then seen next time.
        let Some(inputs) = Inputs::now() else {
            return self.read_cache(processor, retry_after);
        };
        // Held while loading, so that a change is read, and logged, once.
        let mut known = self.named.lock();
        if let Some(loaded) = known.as_ref()
            && loaded.from == inputs
            && loaded.failed_at.is_none_or(|at| at.elapsed() < retry_after)
        {
            return Arc::clone(&loaded.config);
        }
        let (config, load_error) = processor.read_config();
        *known = Some(Loaded {
            from: inputs,
            config: Arc::clone(&config),
            failed_at: load_error.map(|_| Instant::now()),
        });
        config
    }

    /// [`Self::read`] through the cache of `processor`, which is emptied for
    /// a failed load that is `retry_after` old.
    fn read_cache(&self, processor: &SessionProcessor, retry_after: Duration) -> Arc<Config> {
        // Held while loading, so that one caller makes the retry.
        let mut failed_at = self.cache_failed_at.lock();
        let (mut config, mut load_error) = processor.read_config();
        if load_error.is_some() && failed_at.is_some_and(|at| at.elapsed() >= retry_after) {
            processor.invalidate_config_cache();
            (config, load_error) = processor.read_config();
            *failed_at = None;
        }
        *failed_at = load_error.map(|_| failed_at.unwrap_or_else(Instant::now));
        config
    }
}
