//! `exec_guard::timeout_wrapper`: fixture execution runs under GNU `timeout`
//! on Unix and is refused with a clear message on Windows, where `timeout`
//! is `timeout.exe` and Python has no `signal.alarm`.

use codemason_bench::exec_guard::timeout_wrapper;

#[cfg(windows)]
#[test]
fn test_timeout_wrapper_refuses_fixture_execution_on_windows() {
    let error = timeout_wrapper(5).expect_err("Windows is refused");
    assert!(error.contains("Linux and macOS"), "got: {error}");
}

#[cfg(unix)]
#[test]
fn test_timeout_wrapper_wraps_in_gnu_timeout_with_kill_after() {
    let command = timeout_wrapper(5).expect("Unix is supported");
    assert_eq!(command.get_program(), "timeout");
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(args, ["--kill-after=5s", "5s"]);
}
