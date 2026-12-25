//! The idle timeout a sandbox applies to itself, so it needs no running
//! codemason (spec `k8sspec` section 7.6).
//!
//! Every call leaves an empty file in the lease directory, named with the Unix
//! time until which the sandbox must live. One file per deadline means a short
//! call can never shorten the lease of a long one running beside it. The
//! scripts need `sh`, `date`, `mkdir`, `rm` and `sleep` in the sandbox.

use std::time::Duration;

use super::super::sandbox::sq;

/// How often the watch script looks for a live lease.
const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Where a kind of sandbox keeps its leases, and how it ends itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease {
    /// The lease directory inside the sandbox.
    pub dir: &'static str,
    /// The shell command run once no lease is left.
    pub on_expiry: &'static str,
}

/// A pod ends when its main process, the watch script, exits.
pub const POD_LEASE: Lease = Lease {
    dir: "/tmp/.codemason-lease",
    on_expiry: "exit 0",
};

impl Lease {
    /// The script that grants a first lease of `idle`, then runs until no
    /// lease is left and runs [`Lease::on_expiry`].
    #[must_use]
    pub fn watch(&self, idle: Duration) -> String {
        self.watch_in(self.dir, idle, CHECK_INTERVAL)
    }

    /// [`Lease::watch`] on another directory and check interval, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn watch_in(&self, dir: &str, idle: Duration, interval: Duration) -> String {
        // It looks twice before the end: a call may have left a lease behind the
        // first look.
        format!(
            r#"d={dir}; mkdir -p "$d"; : > "$d/$(( $(date +%s) + {idle} ))"
trap 'exit 0' TERM INT
live() {{
  now=$(date +%s); found=1
  for f in "$d"/*; do
    if [ "${{f##*/}}" -gt "$now" ] 2>/dev/null; then found=0; else rm -f "$f"; fi
  done
  return $found
}}
while :; do
  live || live || {on_expiry}
  sleep {interval} & wait $!
done
"#,
            dir = sq(dir),
            idle = idle.as_secs(),
            interval = interval.as_secs(),
            on_expiry = self.on_expiry,
        )
    }

    /// `script` preceded by a lease of `hold` from the moment it runs. The
    /// script's standard input and exit status are left untouched.
    #[must_use]
    pub fn hold(&self, script: &str, hold: Duration) -> String {
        self.hold_in(self.dir, script, hold)
    }

    /// [`Lease::hold`] on another directory, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn hold_in(&self, dir: &str, script: &str, hold: Duration) -> String {
        // No shell variable: `script` must see the environment it would
        // otherwise see.
        let dir = sq(dir);
        let hold = hold.as_secs();
        format!("mkdir -p {dir}; : > {dir}/$(( $(date +%s) + {hold} ))\n{script}")
    }
}
