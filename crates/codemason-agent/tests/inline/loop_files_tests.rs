//! Tests of [`super::within`]: closing the app does not wait for slow files.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::within;

#[test]
fn test_within() {
    assert_eq!(within(Duration::from_secs(60), || 7), Some(7));

    let (release, blocked) = mpsc::channel::<()>();
    let start = Instant::now();
    let slow = within(Duration::from_millis(50), move || {
        blocked.recv_timeout(Duration::from_secs(5)).is_ok()
    });
    assert_eq!(slow, None);
    assert!(start.elapsed() < Duration::from_secs(30), "it was given up");
    drop(release);
}
