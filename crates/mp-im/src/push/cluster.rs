//! Wire format used by Redis peers to exchange IM push notifications.

use crate::updates::types::{PushNotification, PushType, UpdateMessage, WirePushNotification};
use mp_infra::cache::{CacheClient, CacheConnection, CacheOperationError};

/// Logical namespaced Redis channel shared by compatibility and standalone gateways.
pub const PUSH_CHANNEL: &str = "mp:im:cluster:push";

/// Publishes a peer event, reconnecting once for replay-safe presence requests and replies.
pub async fn publish_peer_payload(
    cache: &CacheClient,
    cached: Option<CacheConnection>,
    payload: &[u8],
    is_presence: bool,
) -> Result<CacheConnection, CacheOperationError> {
    if let Some(mut connection) = cached {
        match connection.publish(PUSH_CHANNEL, payload).await {
            Ok(_) => return Ok(connection),
            Err(error) if !is_presence => return Err(error),
            Err(_) => {}
        }
    }
    let mut connection = cache.connect().await?;
    connection.publish(PUSH_CHANNEL, payload).await?;
    Ok(connection)
}

/// Push variant of the existing Redis cluster event protocol.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct ClusterPush {
    /// Registry identity of the publishing node.
    pub origin: u64,
    /// Shared queue when the notification arrived through NATS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nats_group: Option<String>,
    /// Payload in the same format used by the Updates bus.
    pub notification: WirePushNotification,
}

impl ClusterPush {
    /// Wraps a committed account PTS in the Redis-only format consumed by compatibility peers.
    pub fn committed_pts(origin: u64, message: &UpdateMessage) -> Self {
        Self {
            origin,
            nats_group: None,
            notification: WirePushNotification::from_domain(&PushNotification {
                app_id: message.app_id,
                user_id: message.user_id,
                device_ids: Vec::new(),
                push_type: PushType::PtsUpdate,
                update_message: Some(message.clone()),
                seq: message.account_seq,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::{types::UpdatesEvent, write::build_write_pts_event};
    use im_protocol::protocol::{uk_update, UkUpdate, UpdateMessageCtor};

    /// Preserves the existing notification shape and full-width PTS for a Redis-only peer.
    #[test]
    fn committed_pts_matches_existing_redis_push_format() {
        let pts = i64::from(i32::MAX) + 11;
        let UpdatesEvent::WritePts(message) = build_write_pts_event(
            7,
            20,
            0,
            pts,
            0,
            UkUpdate {
                kind: Some(uk_update::Kind::UpdateMessage(UpdateMessageCtor {
                    pts,
                    pts_count: 1,
                    ..Default::default()
                })),
            },
        ) else {
            panic!("expected account PTS");
        };
        let payload = serde_json::to_value(ClusterPush::committed_pts(43, &message)).unwrap();
        assert_eq!(payload["origin"], 43);
        assert!(payload.get("nats_group").is_none());
        assert_eq!(payload["notification"]["app_id"], 7);
        assert_eq!(payload["notification"]["user_id"], 20);
        assert_eq!(payload["notification"]["device_ids"], serde_json::json!([]));
        let decoded: ClusterPush = serde_json::from_value(payload).unwrap();
        let decoded = decoded
            .notification
            .to_domain()
            .unwrap()
            .update_message
            .unwrap();
        assert_eq!(decoded.pts, pts);
        assert_eq!(decoded.update, message.update);
    }
}
