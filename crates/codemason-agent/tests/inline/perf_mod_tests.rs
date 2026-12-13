//! Relocated inline tests for `perf/mod.rs` (ANTIPAT M2 test relocation).
//!
//! The body previously lived in an inline `#[cfg(test)] mod tests` in the
//! source file; it is now compiled from this file via a `#[path]` hook.

use super::*;

/// RAII guard that restores the perf state at the end of a test.
struct StateGuard;
impl Drop for StateGuard {
    fn drop(&mut self) {
        MASTER_ENABLED.store(true, Ordering::Relaxed);
    }
}

#[test]
#[serial_test::serial]
fn default_is_enabled() {
    let _g = StateGuard;
    assert!(agent_perf_enabled());
}

#[test]
#[serial_test::serial]
fn master_enabled_can_be_toggled() {
    let _g = StateGuard;
    set_master_enabled(false);
    assert!(!agent_perf_enabled());
    set_master_enabled(true);
    assert!(agent_perf_enabled());
}
