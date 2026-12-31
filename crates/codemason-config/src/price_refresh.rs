//! The switch of the daily price refresh.
//!
//! A process-wide atomic flag is synchronised with the `price_refresh` field in
//! the user's `codemason.json`. The default is `true`. While it is off, codemason
//! does not contact models.dev and goes on with the prices it has.

use crate::runtime_flag::RuntimeFlag;

static PRICE_REFRESH: RuntimeFlag = RuntimeFlag::new("price_refresh", true);

/// Returns `true` if the daily price refresh is enabled.
#[must_use]
pub fn is_enabled() -> bool {
    PRICE_REFRESH.is_enabled()
}

/// Enable or disable the daily price refresh globally.
pub fn set_enabled(enabled: bool) {
    PRICE_REFRESH.set_enabled(enabled);
}

/// Calls `call` from now on each time the refresh is switched from off to on, in
/// whatever way. Only the first call of this function counts.
pub fn on_switched_on(call: fn()) {
    PRICE_REFRESH.on_switched_on(call);
}

/// Persist the requested price-refresh state to the config file and update the
/// runtime flag.
///
/// Any error during persistence is returned so callers can decide how to
/// report it.
pub fn persist_price_refresh(enabled: bool) -> anyhow::Result<()> {
    PRICE_REFRESH.persist(enabled)
}

/// Load the current config and update the runtime price-refresh flag from its
/// value.
pub fn sync_from_config() {
    PRICE_REFRESH.sync_from_config(true);
}

/// Update the runtime price-refresh flag from an already-loaded config value,
/// avoiding a redundant disk read.
pub fn sync_from_config_value(enabled: bool) {
    PRICE_REFRESH.set_enabled(enabled);
}

/// Toggle the daily price refresh, persist the new state, and return it.
pub fn toggle_persist() -> anyhow::Result<bool> {
    PRICE_REFRESH.toggle_persist()
}
