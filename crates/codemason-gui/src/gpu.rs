//! wgpu device error handling for the window's renderer.
//!
//! wgpu's default uncaptured-error handler panics, so any device-level failure
//! ends the whole process. That includes a swapchain acquire that could not
//! allocate its image, which a user sees as `wgpu error: Out of Memory` in the
//! terminal with the window gone - even though egui-wgpu already knows how to
//! survive it: a failed acquire is reported to
//! `WgpuConfiguration::on_surface_status`, whose default drops the frame and
//! waits for the next repaint. The panic happens first, inside wgpu, so that
//! path never runs.
//!
//! Installing a handler lets the failed frame be dropped instead of the
//! process. A GPU out-of-memory is an environmental failure (driver, compositor
//! or shared-memory pressure), not an app bug, so the window stays open, the
//! failure is reported in the log panel, and the next repaint retries. If the
//! device never recovers, the report says so and the app keeps its state to be
//! restarted rather than losing it to a panic.
//!
//! Dependencies: `eframe` (its `wgpu` and `egui_wgpu` re-exports) and
//! `tracing`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui_wgpu::RenderState;
use eframe::wgpu;

/// Shortest interval between two GPU failure reports.
///
/// A device that fails on every frame must not write a log line per frame: the
/// log panel would be filled by the failure and the window would do nothing but
/// log. One report a second says the window is still failing, and each report
/// carries the number of failures it stands for.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(1);

/// Install codemason's uncaptured-error handler on the window's wgpu device.
///
/// wgpu hands an error to this handler instead of its default handler, which
/// panics. egui-wgpu then treats the failed acquire as a dropped frame
/// (`SurfaceErrorAction::SkipFrame`) and retries on the next repaint.
///
/// # Arguments
///
/// * `render_state` - the render state eframe created for the window; the
///   handler is installed on its device.
pub fn install_error_handler(render_state: &RenderState) {
    let throttle = ReportThrottle::default();
    render_state
        .device
        .on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            let _app = crate::display_loss::app_code();
            let Some(suppressed) = throttle.admit(Instant::now()) else {
                return;
            };
            match &error {
                wgpu::Error::OutOfMemory { .. } => tracing::error!(
                    suppressed,
                    "GPU ran out of memory - the frame was dropped and the next repaint retries. \
                     If the window stops updating, restart codemason."
                ),
                wgpu::Error::Validation { .. } | wgpu::Error::Internal { .. } => {
                    tracing::error!(suppressed, error = %error, "GPU error - the frame was dropped");
                }
            }
        }));
}

/// Rate limiter for GPU failure reports.
///
/// The error handler runs on whichever thread hit the error and an uncaptured
/// error can repeat every frame, so the limiter is shared (`Arc`) and
/// interior-mutable.
#[derive(Default)]
pub struct ReportThrottle {
    /// When the last report was written.
    last: Mutex<Option<Instant>>,
    /// Failures since that report that were not reported.
    suppressed: AtomicU64,
}

impl ReportThrottle {
    /// Decide whether a failure seen at `now` is reported.
    ///
    /// # Arguments
    ///
    /// * `now` - when the failure arrived.
    ///
    /// # Returns
    ///
    /// `Some(n)` when the failure is reported, where `n` is the number of
    /// failures swallowed since the previous report; `None` while the last
    /// report is younger than [`REPORT_INTERVAL`], in which case the failure is
    /// only counted.
    pub fn admit(&self, now: Instant) -> Option<u64> {
        let mut last = self
            .last
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(previous) = *last
            && now.duration_since(previous) < REPORT_INTERVAL
        {
            self.suppressed.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        *last = Some(now);
        Some(self.suppressed.swap(0, Ordering::Relaxed))
    }
}
