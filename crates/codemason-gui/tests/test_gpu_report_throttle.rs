//! The GPU failure report limiter ([`codemason_gui::gpu::ReportThrottle`]).
//!
//! A device that fails on every frame must not write one log line per frame, so
//! the handler reports at most once a second and counts what it swallowed. The
//! limiter is what keeps the log panel readable when a GPU is out of memory and
//! every repaint retries.

use std::time::{Duration, Instant};

use codemason_gui::gpu::{REPORT_INTERVAL, ReportThrottle};

#[test]
fn test_gpu_report_throttle_reports_once_an_interval_and_counts_the_rest() {
    let throttle = ReportThrottle::default();
    let start = Instant::now();

    // The first failure is reported, with nothing suppressed yet.
    assert_eq!(throttle.admit(start), Some(0));

    // Failures inside the interval are counted, not reported.
    assert_eq!(throttle.admit(start + Duration::from_millis(1)), None);
    assert_eq!(throttle.admit(start + Duration::from_millis(500)), None);

    // The next report says how many failures it stands for.
    let second = start + REPORT_INTERVAL;
    assert_eq!(throttle.admit(second), Some(2));

    // A report resets the count, so the following one suppresses nothing.
    assert_eq!(throttle.admit(second + REPORT_INTERVAL), Some(0));
}
