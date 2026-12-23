//! Connects the MCP servers of the launch config in the background.
//!
//! Nothing at start-up waits for the servers, because one can take many seconds.
//! A turn fixes its tools when it begins, though, and a run of a scheduled job
//! is a single turn that may begin right after the start. So [`McpLaunch`] tells
//! such a run when every server has been dealt with.
//!
//! Depends on [`SessionProcessor`] for the client, the tool registry and the
//! event bus.

use std::sync::Arc;

use codemason_config::McpServerConfig;
use tokio::sync::{RwLock, watch};

use super::{McpClient, McpEnableLedger, is_server_enabled};
use crate::event::Event;
use crate::session::processor::SessionProcessor;

/// Whether the servers of the launch config are still being connected. Without
/// any it is settled from the beginning.
#[derive(Debug)]
pub struct McpLaunch {
    settled: watch::Sender<bool>,
}

impl Default for McpLaunch {
    fn default() -> Self {
        Self {
            settled: watch::Sender::new(true),
        }
    }
}

impl McpLaunch {
    /// Waits until each server is connected, has failed or is disabled.
    pub async fn settled(&self) {
        let mut settled = self.settled.subscribe();
        // INTENTIONAL: it fails only without a sender, and `self` has one.
        let _ = settled.wait_for(|settled| *settled).await;
    }

    /// Is unsettled until the returned value is dropped, also by a panic.
    fn begin(&self) -> Connecting {
        self.settled.send_replace(false);
        Connecting(self.settled.clone())
    }
}

/// Settles its [`McpLaunch`] when dropped.
struct Connecting(watch::Sender<bool>);

impl Drop for Connecting {
    fn drop(&mut self) {
        self.0.send_replace(true);
    }
}

impl SessionProcessor {
    /// Connects `servers` one after the other on a background task, through the
    /// published `client`, and registers the tools of each as soon as it is
    /// connected. [`Self::mcp_launch`] is unsettled when this returns, and
    /// settled when the task is done.
    pub fn connect_launch_mcp_servers(
        self: &Arc<Self>,
        client: Arc<RwLock<McpClient>>,
        servers: Vec<(String, McpServerConfig)>,
    ) {
        let connecting = self.mcp_launch.begin();
        let processor = Arc::clone(self);
        tokio::spawn(async move {
            let _connecting = connecting;
            processor.connect_each(&client, servers).await;
        });
    }

    async fn connect_each(
        &self,
        client: &RwLock<McpClient>,
        servers: Vec<(String, McpServerConfig)>,
    ) {
        let total = servers.len();
        let ledger = McpEnableLedger::load();
        let mut mcp_connected = 0u32;
        for (id, cfg) in servers {
            // A server switched off in the ledger (or in codemason.json) is
            // registered as disabled so `/mcp` can still list it and offer
            // to re-enable it, but no child process is spawned.
            if !is_server_enabled(&cfg, &ledger, &id) {
                client.write().await.register_disabled(&id, cfg);
                self.event_bus.publish(Event::McpServerEnabledChanged {
                    server_id: id,
                    enabled: false,
                });
                continue;
            }
            let mut mcp_client = client.write().await;
            let connected = mcp_client.connect(&id, cfg).await.is_ok();
            if connected {
                mcp_connected += 1;
            }
            // Read the status back from the client so the published string
            // is the single source of truth: `connected` on success, else
            // `failed: <reason>` (the client records every failure path),
            // matching what `/mcp` and the startup report display.
            let status = mcp_client
                .servers()
                .iter()
                .find(|server| server.id == id)
                .map_or_else(|| "failed".to_string(), |server| server.status.to_string());
            drop(mcp_client);
            // Here and not only in the app, which `cdmn serve` and the shell
            // commands do not have.
            self.register_mcp_tools().await;
            // Publish per-server status so the TUI (`/mcp`) reflects the
            // real connection state instead of assuming `disabled`.
            self.event_bus.publish(Event::McpStatusChanged {
                server_id: id,
                status,
            });
        }
        tracing::info!(
            connected = mcp_connected,
            total,
            "MCP servers initialized (background)"
        );
        // Completion sentinel: the loop has settled every server. The TUI
        // uses this empty-id `initialized` event to reconcile the tool
        // registry against the shared client and to print the one-shot
        // per-server startup report, once the write lock (which the loop held
        // across every connect) is free. It does not wake `adopt_mcp_client_state`
        // for its own sake, but the next housekeeping pass runs it too.
        self.event_bus.publish(Event::McpStatusChanged {
            server_id: String::new(),
            status: "initialized".to_string(),
        });
    }
}
