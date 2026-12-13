//! Scoped routing for an incoming, persisted v2 plain direct message.

use im_protocol::protocol::{
    message_content, message_envelope, uk_update, ConversationKind, ConversationRef, RelationKind,
    UkUpdate,
};

use super::external_push_failure_store::CANONICAL_DM_RETRY_PREFIX as RETRY_PREFIX;

/// Result of revalidating a persisted message and, where eligible, contacting a push provider.
#[cfg(feature = "gateway-bin")]
pub(crate) enum PlainDmPushResult {
    Sent,
    Terminal(&'static str),
    Transient(String),
}

/// Identifies a committed account update, with endpoint-specific fencing added by the store.
#[cfg(feature = "postgres")]
pub fn retry_event_id(pts: i64) -> String {
    format!("{RETRY_PREFIX}{pts}")
}

/// Recognizes the reserved retry namespace, including a malformed key or a fenced endpoint.
pub fn retry_position(event_id: &str) -> Option<Option<i64>> {
    event_id.strip_prefix(RETRY_PREFIX).map(|position| {
        position
            .split(':')
            .next()
            .and_then(|pts| pts.parse::<i64>().ok())
            .filter(|pts| *pts > 0)
    })
}

/// A server-assigned PTS entry can only cause an alert for its incoming recipient.
#[cfg_attr(not(feature = "postgres"), allow(dead_code))]
pub struct IncomingPlainDm<'a> {
    pub conversation: &'a ConversationRef,
    pub sender: i64,
    pub conv_seq: i64,
}

/// Checks the supported content, direction, silence flag and canonical participant scope.
pub fn incoming(update: &UkUpdate, user_id: i64, pts: i64) -> Option<IncomingPlainDm<'_>> {
    let Some(uk_update::Kind::UpdateMessage(change)) = update.kind.as_ref() else {
        return None;
    };
    let message = change.message.as_ref()?;
    let envelope = message.envelope.as_ref()?;
    let conversation = envelope.conversation.as_ref()?;
    let key = message.key.as_ref()?;
    let message_envelope::Payload::Plain(content) = envelope.payload.as_ref()? else {
        return None;
    };
    let sender = envelope.sender_user_id;
    let participants = [conversation.user_lo, conversation.user_hi];
    if pts <= 0
        || change.pts != pts
        || message.out
        || envelope.version != 1
        || conversation.kind != ConversationKind::Dm as i32
        || conversation.id != 0
        || conversation.user_lo <= 0
        || conversation.user_lo >= conversation.user_hi
        || sender == user_id
        || !participants.contains(&sender)
        || !participants.contains(&user_id)
        || key.author_user_id != sender
        || key.conv_seq <= 0
        || key.random_id != envelope.random_id
        || key.random_id == 0
        || envelope
            .options
            .as_ref()
            .is_some_and(|options| options.silent)
        || envelope.relation.as_ref().is_some_and(|relation| {
            relation.kind != RelationKind::None as i32
                && relation.kind != RelationKind::Reply as i32
        })
        || !matches!(
            content.kind,
            Some(message_content::Kind::Text(_) | message_content::Kind::Media(_))
        )
    {
        return None;
    }
    Some(IncomingPlainDm {
        conversation,
        sender,
        conv_seq: key.conv_seq,
    })
}

#[cfg(feature = "postgres")]
pub use postgres::{read_route, PlainDmRoute};

#[cfg(feature = "postgres")]
mod postgres {
    use diesel::{
        sql_types::{Array, BigInt, Binary, Bool, Text, Uuid as SqlUuid},
        OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
    };
    use mp_kernel::ids::PublicIdKind;
    use prost::Message;
    use uuid::Uuid;

    use crate::{
        envelope::rpc::PgPool,
        push::{endpoint_contract::EndpointStoreError, provider::PushPayload},
        updates::types::UpdatePartitionKey,
    };

    #[derive(QueryableByName)]
    struct AccountEvent {
        #[diesel(sql_type = Binary)]
        message_data: Vec<u8>,
    }

    #[derive(QueryableByName)]
    struct DialogRoute {
        #[diesel(sql_type = SqlUuid)]
        push_ref: Uuid,
        #[diesel(sql_type = BigInt)]
        unread_count: i64,
        #[diesel(sql_type = Array<BigInt>)]
        device_ids: Vec<i64>,
        #[diesel(sql_type = Bool)]
        web_push_eligible: bool,
    }

    /// Ready-to-send metadata and the verified owner scope of its endpoint addresses.
    pub struct PlainDmRoute {
        pub tenant_id: Uuid,
        pub device_ids: Vec<i64>,
        pub payload: PushPayload,
        pub sequence: i64,
        pub web_push_eligible: bool,
        /// Opaque address understood by the independently deployed Web IM router.
        #[cfg(feature = "gateway-bin")]
        pub web_conversation_link: String,
    }

    /// Loads the same routing data for first delivery and retries after a process restart.
    pub async fn read_route(
        pool: PgPool,
        app_id: i64,
        user_id: i64,
        pts: i64,
    ) -> Result<Option<PlainDmRoute>, EndpointStoreError> {
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get()?;
            crate::tenancy::run_for_app(
                &mut conn,
                app_id,
                |app_id| {
                    EndpointStoreError::Validation(format!(
                        "app_id {app_id} is not bound to a tenant"
                    ))
                },
                |tx, tenant| read_dialog_route(tx, tenant, app_id, user_id, pts),
            )
        })
        .await
        .map_err(|_| EndpointStoreError::Internal("IM push route task unavailable".into()))?
    }

    /// Resolves the durable PTS entry and reads the unread count inside its tenant scope.
    fn read_dialog_route(
        tx: &mut PgConnection,
        tenant: Uuid,
        app_id: i64,
        user_id: i64,
        pts: i64,
    ) -> Result<Option<PlainDmRoute>, EndpointStoreError> {
        let partition = UpdatePartitionKey::User { app_id, user_id }.to_db_key();
        let event = diesel::sql_query(
            "SELECT message_data FROM ab_im.pts_messages
              WHERE tenant_id = $1 AND app_id = $2 AND user_id = $3
                AND partition_key = $4 AND pts = $5",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<Text, _>(partition)
        .bind::<BigInt, _>(pts)
        .get_result::<AccountEvent>(tx)
        .optional()?;
        let Some(event) = event else {
            return Ok(None);
        };
        let update = super::UkUpdate::decode(event.message_data.as_slice())
            .map_err(|_| EndpointStoreError::Internal("IM push account update invalid".into()))?;
        let Some(incoming) = super::incoming(&update, user_id, pts) else {
            return Ok(None);
        };
        let conversation = format!(
            "dm:{}:{}",
            incoming.conversation.user_lo, incoming.conversation.user_hi
        );
        let route = diesel::sql_query(
            "SELECT c.push_ref, d.unread_count,
               (m.retracted_at_conv_seq = 0 AND m.date >= statement_timestamp() - INTERVAL '5 minutes') AS web_push_eligible,
               ARRAY(
                 SELECT DISTINCT o.device_id FROM ab_im.device_token_endpoint_owners o
                  WHERE o.tenant_id = $1 AND o.app_id = $2 AND o.user_id = $3
                  ORDER BY o.device_id
               ) AS device_ids
               FROM ab_im.im_conversations c
               JOIN ab_im.im_dialogs d USING (tenant_id, app_id, conversation_id)
               JOIN ab_im.im_messages m USING (tenant_id, app_id, conversation_id)
              WHERE c.tenant_id = $1 AND c.app_id = $2 AND d.user_id = $3
                AND c.conversation_id = $4 AND m.conv_seq = $5 AND m.sender_user_id = $6
                AND c.policy = 1 AND d.unread_count > 0 AND d.read_inbox_max_conv_seq < m.conv_seq",
        )
        .bind::<SqlUuid, _>(tenant)
        .bind::<BigInt, _>(app_id)
        .bind::<BigInt, _>(user_id)
        .bind::<Text, _>(conversation.as_str())
        .bind::<BigInt, _>(incoming.conv_seq)
        .bind::<BigInt, _>(incoming.sender)
        .get_result::<DialogRoute>(tx)
        .optional()?;
        Ok(route.map(|route| PlainDmRoute {
            tenant_id: tenant,
            device_ids: route.device_ids,
            sequence: incoming.conv_seq,
            web_push_eligible: route.web_push_eligible,
            #[cfg(feature = "gateway-bin")]
            web_conversation_link: web_conversation_link(app_id, &conversation),
            payload: PushPayload {
                title: None,
                body: Some("New message".into()),
                data: [
                    ("type".into(), "im".into()),
                    (
                        "session_ref".into(),
                        PublicIdKind::ImConversation.encode(route.push_ref.as_u128()),
                    ),
                    ("unread".into(), route.unread_count.to_string()),
                ]
                .into(),
                badge: Some(u32::try_from(route.unread_count).unwrap_or(u32::MAX)),
                sound: Some("default".into()),
            },
        }))
    }

    /// Uses the stable Web IM route encoding without exposing the participant IDs to the worker.
    #[cfg(feature = "gateway-bin")]
    fn web_conversation_link(app_id: i64, conversation: &str) -> String {
        use sha2::{Digest, Sha256};
        let coordinates =
            serde_json::json!(["web-im-conversation-v1", app_id.to_string(), conversation]);
        format!("conv_{:x}", Sha256::digest(coordinates.to_string()))
    }
}
