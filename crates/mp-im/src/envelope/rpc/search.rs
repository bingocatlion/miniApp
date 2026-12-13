//! Bounded search over the authenticated Wire2 conversation history.

use std::time::Duration;

use im_protocol::{
    protocol::{
        message_content, message_envelope, ApiMethodId, MessagesSearchRequest,
        MessagesSearchResponse, StoredMessage,
    },
    server::rpc::{RpcCancellationToken, RpcHandler, RpcHandlerFuture},
    ProtocolError, ProtocolResult, RpcContext,
};
use prost::Message;

use crate::envelope::{
    history::{read_page, EnvelopeHistoryPosition, EnvelopeHistoryQuery},
    EnvelopeStorageError,
};

use super::{
    read::{canonical_history_target, dialog_snapshot_scope},
    rpc_error, PgPool,
};

const SCAN_LIMIT: usize = 128;
const RESULT_LIMIT: i32 = 50;
const KEYWORD_LIMIT: usize = 64;

/// Scans one authorized history range per RPC, using the same visibility as history reads.
pub(super) struct SearchMessages(pub(super) PgPool);

impl RpcHandler for SearchMessages {
    /// Serves PostgreSQL reads through the dispatcher that supports blocking tasks.
    fn handle(&self, _context: &RpcContext, _params: &[u8]) -> ProtocolResult<Vec<u8>> {
        Err(ProtocolError::InternalError(
            "message search requires asynchronous dispatch".into(),
        ))
    }

    /// Registers this PostgreSQL read with the cancellable dispatcher.
    fn supports_async_dispatch(&self) -> bool {
        true
    }

    /// Uses the existing wire method, with the explicit canonical conversation selector.
    fn method_id(&self) -> i32 {
        ApiMethodId::ApiMessagesSearch as i32
    }

    /// Gives the bounded read the same deadline as canonical history.
    fn timeout(&self) -> Duration {
        Duration::from_secs(10)
    }

    /// Validates the private endpoints before checkout and applies group membership in PostgreSQL.
    fn handle_async<'a>(
        &'a self,
        context: &'a RpcContext,
        params: &'a [u8],
        cancellation: RpcCancellationToken,
    ) -> RpcHandlerFuture<'a> {
        Box::pin(async move {
            let scope = dialog_snapshot_scope(context)?
                .ok_or_else(|| rpc_error(501, "MESSAGE_ENVELOPE_V2_REQUIRED"))?;
            let request = MessagesSearchRequest::decode(params)
                .map_err(|_| rpc_error(400, "MESSAGE_SEARCH_INVALID"))?;
            let target = canonical_history_target(&scope, request.conversation.as_ref())?;
            let (keyword, position, limit) = search_params(&request)?;
            let pool = self.0.clone();
            tokio::task::spawn_blocking(move || {
                if cancellation.is_cancelled() {
                    return Err(rpc_error(408, "RPC_CANCELLED"));
                }
                let mut conn = pool
                    .get()
                    .map_err(|_| rpc_error(503, "IM_SEARCH_UNAVAILABLE"))?;
                if cancellation.is_cancelled() {
                    return Err(rpc_error(408, "RPC_CANCELLED"));
                }
                let app_id = scope.app_id;
                let page = read_page(
                    &mut conn,
                    &EnvelopeHistoryQuery {
                        scope,
                        target,
                        position,
                        limit: SCAN_LIMIT as i64 + 1,
                    },
                )
                .map_err(search_error)?;
                let scanned = page.messages.len().min(SCAN_LIMIT);
                let response = search_page(page.messages, &keyword, limit);
                tracing::debug!(
                    app_id,
                    scanned,
                    matches = response.messages.len(),
                    "read conversation search page"
                );
                Ok(response.encode_to_vec())
            })
            .await
            .map_err(|_| rpc_error(503, "IM_SEARCH_UNAVAILABLE"))?
        })
    }
}

/// Allows one literal query and a full-width cursor without legacy search options.
fn search_params(
    request: &MessagesSearchRequest,
) -> ProtocolResult<(String, EnvelopeHistoryPosition, usize)> {
    if request.peer.is_some()
        || request.from_id.is_some()
        || request.saved_peer_id.is_some()
        || !request.saved_reaction.is_empty()
        || request.top_msg_id.is_some()
        || request.filter.is_some()
        || request.min_date != 0
        || request.max_date != 0
        || request.offset_id != 0
        || request.add_offset != 0
        || request.max_id != 0
        || request.min_id != 0
        || request.hash != 0
    {
        return Err(rpc_error(400, "MESSAGE_SEARCH_SELECTOR_CONFLICT"));
    }
    let keyword = request.q.trim();
    if keyword.is_empty() || keyword.chars().take(KEYWORD_LIMIT + 1).count() > KEYWORD_LIMIT {
        return Err(rpc_error(400, "MESSAGE_SEARCH_QUERY_INVALID"));
    }
    let position = match request.before_conv_seq {
        0 => EnvelopeHistoryPosition::Latest,
        seq if seq > 0 => EnvelopeHistoryPosition::Before(seq),
        _ => return Err(rpc_error(400, "MESSAGE_SEARCH_CURSOR_INVALID")),
    };
    let limit = match request.limit {
        0 => 25,
        value if (1..=RESULT_LIMIT).contains(&value) => value as usize,
        _ => return Err(rpc_error(400, "LIMIT_INVALID")),
    };
    Ok((keyword.to_lowercase(), position, limit))
}

/// Returns a continuation after the last inspected sequence when older rows remain.
fn search_page(rows: Vec<StoredMessage>, keyword: &str, limit: usize) -> MessagesSearchResponse {
    let mut rows = rows.into_iter();
    let mut messages = Vec::with_capacity(limit);
    let mut last_scanned = 0;
    for message in rows.by_ref().take(SCAN_LIMIT) {
        last_scanned = message.key.as_ref().map_or(0, |key| key.conv_seq);
        if searchable_text(&message).is_some_and(|text| text.to_lowercase().contains(keyword)) {
            messages.push(message);
            if messages.len() == limit {
                break;
            }
        }
    }
    MessagesSearchResponse {
        messages,
        next_before_conv_seq: if rows.next().is_some() {
            last_scanned
        } else {
            0
        },
        ..Default::default()
    }
}

/// Matches visible PLAIN text or a media caption, excluding quotes, relations and sealed data.
fn searchable_text(message: &StoredMessage) -> Option<&str> {
    if message
        .annotations
        .as_ref()
        .is_some_and(|value| value.retracted_at_conv_seq != 0)
    {
        return None;
    }
    let message_envelope::Payload::Plain(content) = message.envelope.as_ref()?.payload.as_ref()?
    else {
        return None;
    };
    let content = message
        .annotations
        .as_ref()
        .and_then(|annotations| annotations.edited_content.as_ref())
        .unwrap_or(content);
    match content.kind.as_ref()? {
        message_content::Kind::Text(text) => Some(&text.text),
        message_content::Kind::Media(media) => Some(&media.caption),
        _ => None,
    }
}

/// Preserves authorization and policy errors without exposing database details.
fn search_error(error: EnvelopeStorageError) -> ProtocolError {
    match error {
        EnvelopeStorageError::Validation(reason) if reason == "GROUP_HISTORY_NOT_AVAILABLE" => {
            rpc_error(404, reason)
        }
        EnvelopeStorageError::Validation(reason) if reason == "IM_HISTORY_POLICY_UNSUPPORTED" => {
            rpc_error(501, reason)
        }
        _ => rpc_error(503, "IM_SEARCH_UNAVAILABLE"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{MediaContent, MessageContent, MessageEnvelope, MessageKey};

    /// Keeps the active search method reachable through the protocol retirement guard.
    #[test]
    fn should_allow_registered_conversation_search_through_the_protocol_guard() {
        assert!(!crate::protocol::RETIRED_UPSTREAM_METHODS
            .contains(&(ApiMethodId::ApiMessagesSearch as i32 as u32)));
    }

    /// Builds a projected media row with exact sequence coordinates.
    fn caption(seq: i64, text: &str) -> StoredMessage {
        StoredMessage {
            key: Some(MessageKey {
                conv_seq: seq,
                ..Default::default()
            }),
            envelope: Some(MessageEnvelope {
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Media(MediaContent {
                        caption: text.into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Preserves progress when the first bounded range contains no matches.
    #[test]
    fn should_continue_past_a_full_unmatched_range_before_returning_an_older_caption() {
        const OLDER: i64 = 9_007_199_254_740_993;
        let mut rows: Vec<_> = (1..=SCAN_LIMIT as i64)
            .rev()
            .map(|offset| caption(OLDER + offset, "无关说明"))
            .collect();
        rows.push(caption(OLDER, "说明 PHOTO %"));
        let page = search_page(rows, "photo %", 25);
        assert!(page.messages.is_empty());
        assert_eq!(page.next_before_conv_seq, OLDER + 1);
        let older = search_page(vec![caption(OLDER, "说明 PHOTO %")], "photo %", 25);
        assert_eq!(older.messages[0].key.as_ref().unwrap().conv_seq, OLDER);
        assert_eq!(older.next_before_conv_seq, 0);
    }

    /// Prevents mixed selectors and protects the gateway from oversized search requests.
    #[test]
    fn should_reject_conflicting_selectors_and_invalid_search_arguments() {
        let valid = MessagesSearchRequest {
            q: "  查询  ".into(),
            limit: 50,
            ..Default::default()
        };
        assert!(
            matches!(search_params(&valid), Ok((query, EnvelopeHistoryPosition::Latest, 50)) if query == "查询")
        );
        for invalid in [
            MessagesSearchRequest {
                peer: Some(Default::default()),
                ..valid.clone()
            },
            MessagesSearchRequest {
                q: "界".repeat(65),
                ..valid.clone()
            },
            MessagesSearchRequest {
                before_conv_seq: -1,
                ..valid.clone()
            },
            MessagesSearchRequest { limit: 51, ..valid },
        ] {
            assert!(matches!(
                search_params(&invalid),
                Err(ProtocolError::RpcError { code: 400, .. })
            ));
        }
    }
}
