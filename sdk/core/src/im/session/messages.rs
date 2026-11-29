//! Committed message notifications scoped to one application launch.

use super::ImLease;
use crate::updates::{SdkUpdate, UpdateListener};
use tokio::sync::broadcast;

const MESSAGE_EVENT_CAPACITY: usize = 64;

/// A committed private message and its canonical history coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppImMessage {
    pub conversation: String,
    pub conv_seq: i64,
    pub author_user_id: i64,
    pub outgoing: bool,
    pub text: Option<String>,
}

/// A committed message or an indication that a slow reader must reload history.
#[derive(Debug, PartialEq, Eq)]
pub enum AppImMessageEvent {
    Message(AppImMessage),
    HistoryRequired { skipped: u64 },
}

/// One listener's position in the application launch's bounded stream.
pub struct AppImMessages {
    lease: ImLease,
    receiver: broadcast::Receiver<AppImMessage>,
}

impl AppImMessages {
    /// Retains a receiver and the launch authority without keeping the SDK alive.
    pub(super) fn new(lease: ImLease, receiver: broadcast::Receiver<AppImMessage>) -> Self {
        Self { lease, receiver }
    }

    /// Returns the next committed message, a history reload signal, or the end of the launch.
    pub async fn next(&mut self) -> Option<AppImMessageEvent> {
        self.lease.check().ok()?;
        let result = tokio::select! {
            biased;
            () = self.lease.ended() => return None,
            result = self.receiver.recv() => result,
        };
        self.lease.check().ok()?;
        match result {
            Ok(message) => Some(AppImMessageEvent::Message(message)),
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                Some(AppImMessageEvent::HistoryRequired { skipped })
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

/// Creates the slot's bounded message stream. Each subscriber has an independent cursor.
pub(super) fn channel() -> broadcast::Sender<AppImMessage> {
    broadcast::channel(MESSAGE_EVENT_CAPACITY).0
}

/// Projects an update after the canonical account transaction has committed.
pub(super) struct AppMessageDispatch {
    account: i64,
    sender: broadcast::Sender<AppImMessage>,
}

impl AppMessageDispatch {
    /// Connects one authenticated transport's updates to its application launch.
    pub(super) fn new(account: i64, sender: broadcast::Sender<AppImMessage>) -> Self {
        Self { account, sender }
    }
}

impl UpdateListener for AppMessageDispatch {
    /// Enqueues a private message without waiting for native UI callbacks.
    fn on_update(&self, update: SdkUpdate) {
        let SdkUpdate::NewMessage { message } = update else {
            return;
        };
        let peer = message.peer_id;
        let author = if message.is_outgoing {
            self.account
        } else {
            peer
        };
        // The local projection uses kind 1 for PeerUser and a full-width message_id for DM v2.
        if message.peer_type != 1
            || message.from_id_type != 1
            || peer <= 0
            || message.from_id != author
            || message.message_id <= 0
            || message.is_e2e
            || message.is_pending
        {
            return;
        }
        let conversation = format!("dm:{}:{}", self.account.min(peer), self.account.max(peer));
        let _ = self.sender.send(AppImMessage {
            conversation,
            conv_seq: message.message_id,
            author_user_id: author,
            outgoing: message.is_outgoing,
            text: message.message_text,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_session::AppLifetime;
    use tokio_util::sync::CancellationToken;

    /// A lagging reader receives a reload signal and a revoked launch discards queued callbacks.
    #[tokio::test]
    async fn reports_lag_and_ends_the_stream_on_binding_revocation() {
        let sender = channel();
        let revoked = CancellationToken::new();
        let lease = ImLease {
            lifetime: AppLifetime::new(
                revoked.clone(),
                CancellationToken::new(),
                chrono::Utc::now() + chrono::Duration::minutes(1),
            ),
            container: [0; 32],
        };
        let mut reader = AppImMessages::new(lease, sender.subscribe());
        for sequence in 1..=(MESSAGE_EVENT_CAPACITY as i64 + 1) {
            sender
                .send(AppImMessage {
                    conversation: "dm:123:456".into(),
                    conv_seq: sequence,
                    author_user_id: 456,
                    outgoing: false,
                    text: None,
                })
                .unwrap();
        }
        assert_eq!(
            reader.next().await,
            Some(AppImMessageEvent::HistoryRequired { skipped: 1 })
        );
        assert!(
            matches!(reader.next().await, Some(AppImMessageEvent::Message(message)) if message.conv_seq == 2)
        );
        revoked.cancel();
        assert_eq!(reader.next().await, None);
    }
}
