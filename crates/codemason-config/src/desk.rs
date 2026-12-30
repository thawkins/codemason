//! The `DESK` switch: whether models may look at windows that the person shares.
//!
//! It differs from the other switches ([`crate::yolo`]) in one point: only a
//! person can turn it on. A model that can edit files can write
//! `codemason.json`, so the saved value counts only with a proof that the app
//! made (`Storage::new_desk_proof` in `codemason-storage`), and only at the start
//! of the app. That is why [`crate::sync_runtime_flags`] leaves this switch alone.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

use crate::Config;

/// The key of the switch in `codemason.json`.
const KEY: &str = "desk";

static DESK: AtomicBool = AtomicBool::new(false);

/// The saved switch, `desk` in the user's `codemason.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeskConfig {
    /// Whether it was on.
    #[serde(default)]
    pub on: bool,
    /// The proof that a person turned it on. Without a valid one, `on` counts as off.
    #[serde(default)]
    pub proof: String,
}

impl DeskConfig {
    /// Whether nothing is saved.
    pub(crate) fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// What the saved switch meant at the start of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// It is on: a person had turned it on.
    On,
    /// It is off.
    Off,
    /// The file says on, but without a valid proof. It is off, and the person
    /// should be told.
    Unproven,
}

/// Whether models may look at the shared windows.
#[must_use]
pub fn is_on() -> bool {
    DESK.load(Ordering::SeqCst)
}

/// Take over the saved switch. For the start of the app only.
///
/// # Arguments
///
/// * `saved` - `desk` of the loaded config.
/// * `is_proven` - whether the storage confirms the proof in `saved`.
///
/// # Returns
///
/// What the switch is now, and why.
pub fn start(saved: &DeskConfig, is_proven: bool) -> Started {
    let started = match (saved.on, is_proven) {
        (true, true) => Started::On,
        (true, false) => Started::Unproven,
        (false, _) => Started::Off,
    };
    DESK.store(started == Started::On, Ordering::SeqCst);
    started
}

/// Turn the switch on until the app ends, without saving it.
///
/// Call it only for a person's click in the app's own dialog.
pub fn turn_on_for_now() {
    DESK.store(true, Ordering::SeqCst);
}

/// Turn the switch on and save it.
///
/// Call it only for a person's click in the app's own dialog.
///
/// # Arguments
///
/// * `proof` - a new proof from the storage.
///
/// # Errors
///
/// The switch could not be saved. It is on, until the app ends.
pub fn turn_on(proof: &str) -> anyhow::Result<()> {
    turn_on_for_now();
    let saved = serde_json::to_value(DeskConfig {
        on: true,
        proof: proof.to_string(),
    })?;
    Config::edit_global_config(|config| {
        config.insert(KEY.to_string(), saved);
        Ok(true)
    })?;
    Ok(())
}

/// Turn the switch off and take it out of the file.
///
/// # Errors
///
/// The file could not be changed. The switch is off all the same.
pub fn turn_off() -> anyhow::Result<()> {
    DESK.store(false, Ordering::SeqCst);
    Config::edit_global_config(|config| Ok(config.remove(KEY).is_some()))?;
    Ok(())
}
