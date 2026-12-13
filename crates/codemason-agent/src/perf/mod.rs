//! Agent-loop performance subsystem.
//!
//! Centralises the runtime master switch used by the `AgentPerf`
//! specification (`specs/AgentPerf/SPEC.md`):
//!
//! * [`agent_perf_enabled`] - master switch consulted by all performance
//!   optimisations; allows the entire subsystem to be turned off without
//!   recompiling.
//!
//! The helpers are deliberately tiny and side-effect-free: the agent action
//! loop consults them on every iteration, so they must be lock-free.

use std::sync::atomic::{AtomicBool, Ordering};

static MASTER_ENABLED: AtomicBool = AtomicBool::new(true);

/// Set the master enable flag for the entire perf subsystem.
///
/// When `false`, every performance optimisation short-circuits.  This is
/// the runtime equivalent of `agent_perf.enabled: false` in `codemason.json`.
pub fn set_master_enabled(enabled: bool) {
    MASTER_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Return whether the perf subsystem is enabled.
///
/// Defaults to `true`; consults [`set_master_enabled`] for runtime overrides.
#[must_use]
pub fn agent_perf_enabled() -> bool {
    MASTER_ENABLED.load(Ordering::Relaxed)
}
#[cfg(test)]
#[path = "../../tests/inline/perf_mod_tests.rs"]
mod tests;
