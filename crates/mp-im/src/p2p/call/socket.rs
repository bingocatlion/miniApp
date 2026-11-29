//! Local delivery of call updates to authenticated business connections.

use std::time::Duration;

use im_protocol::{
    protocol::{uk_update, uk_updates, UkUpdate, UkUpdates, UpdateShortCtor},
    server::{MessageServer, ServerStorage},
};

/// Reports whether an authenticated connection can receive a call for this exact app and device.
pub fn is_call_device_online<S: ServerStorage>(
    server: &MessageServer<S>,
    app_id: i64,
    account_id: i64,
    device_id: i64,
) -> bool {
    connection_ids(server, app_id, account_id, device_id)
        .next()
        .is_some()
}

/// Queues the update on eligible local connections before reporting successful delivery.
pub async fn deliver_local_call<S: ServerStorage>(
    server: &MessageServer<S>,
    app_id: i64,
    account_id: i64,
    device_id: i64,
    expires_at: i64,
    update: uk_update::Kind,
) -> bool {
    let updates = UkUpdates {
        kind: Some(uk_updates::Kind::UpdateShort(UpdateShortCtor {
            update: Some(UkUpdate { kind: Some(update) }),
            date: i32::try_from(chrono::Utc::now().timestamp()).unwrap_or(i32::MAX),
        })),
    };
    let mut delivered = false;
    for connection_id in connection_ids(server, app_id, account_id, device_id) {
        let remaining = expires_at.saturating_sub(chrono::Utc::now().timestamp_millis());
        if remaining <= 0 {
            break;
        }
        delivered |= matches!(
            tokio::time::timeout(
                Duration::from_millis(remaining as u64),
                server.send_update_to_connection(account_id, &connection_id, updates.clone()),
            )
            .await,
            Ok(Ok(()))
        );
    }
    tracing::debug!(app_id, delivered, "p2p call update routed to device");
    delivered
}

/// Filters live normal connections to the authenticated app, account and device.
fn connection_ids<S: ServerStorage>(
    server: &MessageServer<S>,
    app_id: i64,
    account_id: i64,
    device_id: i64,
) -> impl Iterator<Item = String> {
    server
        .online_registry()
        .normal_connections_for_device(device_id)
        .into_iter()
        .filter(move |connection| {
            connection.app_id == Some(app_id)
                && connection.user_id == Some(account_id)
                && connection.tenant_id.is_some()
                && connection.auth_session_id.is_some()
        })
        .map(|connection| connection.connection_id)
}
