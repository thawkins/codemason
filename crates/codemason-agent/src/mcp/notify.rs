//! Server notifications from MCP connections (piegap FR-003).
//!
//! rmcp hands every notification a server pushes to the connection's
//! [`rmcp::ClientHandler`]. The client used to connect with rmcp's no-op `()`
//! handler, so all of them were dropped. [`NotificationForwarder`] replaces it:
//! it forwards the notifications that carry news for the user into a bounded
//! channel, from which the app delivers them to the focused session through
//! [`crate::trigger::McpNotificationAdapter`].
//!
//! Forwarded: `notifications/message` (a server log message),
//! `notifications/resources/updated`, and a server's own custom
//! notifications. Not forwarded: protocol housekeeping (progress, cancelled,
//! the list-changed notices, task status, subscription acks), which
//! describes our own calls or the server's catalogue rather than news.
//!
//! The channel is bounded at [`MCP_NOTIFICATION_CAPACITY`]. A full channel
//! drops the new notification with a warning: a flooding server must not grow
//! memory or stall its connection, and tokio's channel cannot drop the oldest.

// Logging is deprecated by MCP SEP-2577, but servers on earlier protocol
// versions still push log messages, and they are the main news a server sends.
#[allow(deprecated)]
use rmcp::model::LoggingMessageNotificationParam;
use rmcp::model::{CustomNotification, ResourceUpdatedNotificationParam};
use rmcp::service::{MaybeSendFuture, NotificationContext, RoleClient};
use tokio::sync::mpsc::error::TrySendError;

use crate::trigger::McpNotification;

/// How many notifications may wait for the app before new ones are dropped.
pub const MCP_NOTIFICATION_CAPACITY: usize = 256;

/// The sending end every MCP connection forwards notifications into.
pub type McpNotificationSink = tokio::sync::mpsc::Sender<McpNotification>;

/// A bounded notification channel of [`MCP_NOTIFICATION_CAPACITY`].
///
/// # Returns
///
/// The sink for the connections and the receiver the app drains.
#[must_use]
pub fn notification_channel() -> (
    McpNotificationSink,
    tokio::sync::mpsc::Receiver<McpNotification>,
) {
    tokio::sync::mpsc::channel(MCP_NOTIFICATION_CAPACITY)
}

/// The client handler of one MCP connection: forwards its server's
/// notifications into a sink and keeps rmcp's default for everything else.
#[derive(Debug, Clone)]
pub struct NotificationForwarder {
    /// The server the connection belongs to.
    server_id: String,
    /// Where notifications go; `None` drops them (no consumer wired).
    sink: Option<McpNotificationSink>,
}

impl NotificationForwarder {
    /// A forwarder for `server_id`'s connection.
    ///
    /// # Arguments
    ///
    /// * `server_id` - the server the connection belongs to.
    /// * `sink` - the channel to forward into; `None` drops notifications.
    #[must_use]
    pub fn new(server_id: &str, sink: Option<McpNotificationSink>) -> Self {
        Self {
            server_id: server_id.to_string(),
            sink,
        }
    }

    /// Queue one notification without waiting; drops it when the channel is
    /// full (with a warning) or closed.
    ///
    /// # Arguments
    ///
    /// * `method` - the JSON-RPC method.
    /// * `params` - the notification's params.
    #[doc(hidden)]
    pub fn forward(&self, method: &str, params: serde_json::Value) {
        let Some(sink) = &self.sink else {
            return;
        };
        match sink.try_send(McpNotification::new(&self.server_id, method, params)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => tracing::warn!(
                server_id = %self.server_id,
                method,
                "MCP notification queue is full; dropping a notification"
            ),
            Err(TrySendError::Closed(_)) => tracing::debug!(
                server_id = %self.server_id,
                method,
                "MCP notification queue is closed; dropping a notification"
            ),
        }
    }
}

impl rmcp::ClientHandler for NotificationForwarder {
    // See the `LoggingMessageNotificationParam` import: still sent by servers
    // on earlier protocol versions.
    #[allow(deprecated)]
    fn on_logging_message(
        &self,
        params: LoggingMessageNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) -> impl Future<Output = ()> + MaybeSendFuture + '_ {
        self.forward(
            "notifications/message",
            serde_json::to_value(params).unwrap_or_default(), // no-error-ok: a plain struct always serializes
        );
        std::future::ready(())
    }

    fn on_resource_updated(
        &self,
        params: ResourceUpdatedNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) -> impl Future<Output = ()> + MaybeSendFuture + '_ {
        self.forward(
            "notifications/resources/updated",
            serde_json::to_value(params).unwrap_or_default(), // no-error-ok: a plain struct always serializes
        );
        std::future::ready(())
    }

    fn on_custom_notification(
        &self,
        notification: CustomNotification,
        _context: NotificationContext<RoleClient>,
    ) -> impl Future<Output = ()> + MaybeSendFuture + '_ {
        self.forward(
            &notification.method,
            notification.params.unwrap_or(serde_json::Value::Null),
        );
        std::future::ready(())
    }
}

/// The notification channel a [`crate::session::processor::SessionProcessor`]
/// owns: every MCP client forwards into its sink, and one consumer (the app)
/// takes its receiver.
#[derive(Debug)]
pub struct McpNotificationQueue {
    /// Cloned into each MCP client.
    sink: McpNotificationSink,
    /// Taken once by the consumer.
    receiver: parking_lot::Mutex<Option<tokio::sync::mpsc::Receiver<McpNotification>>>,
}

impl Default for McpNotificationQueue {
    fn default() -> Self {
        let (sink, receiver) = notification_channel();
        Self {
            sink,
            receiver: parking_lot::Mutex::new(Some(receiver)),
        }
    }
}

impl McpNotificationQueue {
    /// A sink for one more MCP client.
    #[must_use]
    pub fn sink(&self) -> McpNotificationSink {
        self.sink.clone()
    }

    /// The receiver, for the first caller only; later calls get `None`.
    #[must_use]
    pub fn take_receiver(&self) -> Option<tokio::sync::mpsc::Receiver<McpNotification>> {
        self.receiver.lock().take()
    }
}
