//! Inline tests for `mod.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

use super::*;

/// A stdio child leads its own process group (`process_group(0)` at spawn)
/// and the kill primitive kills the *group*: launcher commands (`npx`, ...)
/// fork the real server (`node`) and exit, so killing only the recorded pid
/// orphans the process actually holding the stdio pipes. Proven with a `sh`
/// child that forks a grandchild `sleep` before replacing itself.
///
/// This exercises the `kill_stdio_child` primitive directly; the shutdown()
/// teardown of a child spawned through `McpClient::connect` is covered by
/// [`shutdown_kills_a_connected_stdio_child`]. No rmcp transport is used here:
/// `().serve(transport)` would block on a JSON-RPC handshake `sleep` never
/// answers.
#[tokio::test]
async fn kill_stdio_child_kills_a_spawned_process_group() {
    let mut child = tokio::process::Command::new("sh")
        .args(["-c", "sh -c 'sleep 600' & exec sleep 600"])
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .expect("spawn sh");
    let leader_pid = child.id().expect("child pid is recorded");

    // Directly exercise the group-kill primitives: this is the same pair
    // `kill_stdio_child` issues for the pid the stdio spawn records.
    //
    // Under parallel load the launcher's `&` fork can land *after* the first
    // `killpg`, leaving one group member alive; that is the exact window the
    // production sweep re-enumerates for, so bound-poll until the group is
    // empty rather than asserting on a single racy sample. The child has to be
    // reaped each pass: an unreaped zombie still answers both signal-0 probes
    // as a live member of its group.
    let mut leader_alive = true;
    let mut group_alive = true;
    for _ in 0..200 {
        kill_stdio_child(leader_pid);
        let _ = child.try_wait();
        // The leader pid must return ESRCH to a signal-0 probe, and the group
        // must hold no live member once teardown settles. A killed grandchild
        // is re-parented to PID 1; where PID 1 is not an init that reaps
        // promptly (a container), it lingers as a zombie that still answers
        // `killpg(pgid, 0)`. A zombie has exited and holds no pipes, so it is
        // not a survivor: only non-zombie members count.
        #[allow(unsafe_code)]
        // approved: kill signal-0 probe is harmless; no safe std alternative
        unsafe {
            leader_alive = libc::kill(leader_pid as libc::pid_t, 0) == 0;
        }
        group_alive = process_group_members(leader_pid).into_iter().any(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/stat"))
                .ok()
                .and_then(|stat| stat_field_after_comm(&stat, 0).map(|s| s != "Z"))
                .unwrap_or(false)
        });
        if !leader_alive && !group_alive {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let _ = child.wait().await;

    assert!(
        !leader_alive,
        "leader pid {leader_pid} must be killed by shutdown"
    );
    assert!(
        !group_alive,
        "process group {leader_pid} must be empty after shutdown"
    );
}

/// Whether `pid` is a live (non-zombie) process.
fn pid_is_live(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat_field_after_comm(&stat, 0).map(|state| state != "Z"))
        .unwrap_or(false)
}

/// Write a minimal MCP stdio server script that answers the handshake and
/// stays alive until its stdin closes.
fn write_handshake_server(name: &str) -> std::path::PathBuf {
    const SCRIPT: &str = r#"
import json
import sys

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    message = json.loads(line)
    if "id" not in message:
        continue
    method = message.get("method")
    if method == "initialize":
        result = {
            "protocolVersion": message["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "handshake-server", "version": "1.0.0"},
        }
    elif method == "tools/list":
        result = {"tools": []}
    else:
        result = {}
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": message["id"], "result": result}) + "\n")
    sys.stdout.flush()
"#;
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/temp/mcp-shutdown-kill")
        .join(std::process::id().to_string());
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join(name);
    std::fs::write(&path, SCRIPT).expect("write script");
    std::fs::canonicalize(&path).expect("canonicalize script")
}

/// `McpClient::shutdown` kills the stdio child a real `connect` spawned: the
/// recorded pid must leave the process table and its group hold no live
/// member. Deleting the `kill_stdio_child(pid)` call from `shutdown()` (or the
/// recorded pid being dropped at spawn) fails this test.
#[tokio::test]
async fn shutdown_kills_a_connected_stdio_child() {
    let script = write_handshake_server("handshake_server.py");
    let config = McpServerConfig {
        type_: McpTransport::Stdio,
        command: Some("python3".to_string()),
        args: vec![script.to_string_lossy().into_owned()],
        ..McpServerConfig::default()
    };
    let mut client = McpClient::new();
    client
        .connect("shutdown-kill", config)
        .await
        .expect("the stdio server connects");
    let pid = {
        let conns = client.connections.read().await;
        match conns.get("shutdown-kill") {
            Some(McpConnection::Rmcp(_, Some(pid))) => *pid,
            _ => panic!("the stdio connection must record its spawned child pid"),
        }
    };
    assert!(
        pid_is_live(pid),
        "child pid {pid} must be alive after connect"
    );

    client.shutdown().await;

    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let leader_alive = pid_is_live(pid);
        let group_alive = process_group_members(pid).into_iter().any(pid_is_live);
        if !leader_alive && !group_alive {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "shutdown left the stdio child {pid} (or its group) alive"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}
