//! The launch config for a view that reads them every second.
//!
//! The cache of [`SessionProcessor::load_config_cached`] does not work while
//! `CODEMASON_CONFIG` or `CODEMASON_CONFIG_CONTENT` is set: each call then reads
//! the files, and logs a broken one. Here the result of a load, also of a failed
//! one, is kept until something that a load reads has changed.
//!
//! Depends on `codemason-config` for the config and the places of its files.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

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
    /// The inputs as they are now, or `None` when no variable is set, so that
    /// the cache of the processor works.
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

/// The launch config as last loaded, and from what.
#[derive(Default)]
pub(super) struct ViewConfig(Mutex<Option<(Inputs, Arc<Config>)>>);

impl ViewConfig {
    /// The config that `processor` works with now.
    pub(super) fn read(&self, processor: &SessionProcessor) -> Arc<Config> {
        // Taken before the load: a change during it is then seen next time.
        let Some(inputs) = Inputs::now() else {
            return processor.load_config_cached();
        };
        // Held while loading, so that a change is read, and logged, once.
        let mut known = self.0.lock();
        if let Some((from, config)) = known.as_ref()
            && *from == inputs
        {
            return Arc::clone(config);
        }
        let config = processor.load_config_cached();
        *known = Some((inputs, Arc::clone(&config)));
        config
    }
}
