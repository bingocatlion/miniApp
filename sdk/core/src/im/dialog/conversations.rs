use crate::errors::Result;
use crate::p2p::storage::P2pMessageStore;
use crate::p2p::P2pPeerType;
use crate::storage::SdkStorage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Source storage that produced a unified conversation row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnifiedConversationSource {
    Im,
    P2p,
}

/// App-layer peer type after mapping normal IM and P2P sessions into one list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UnifiedConversationPeerType {
    ImPrivate,
    P2pPrivate,
    P2pGroup,
}

/// Conversation summary returned to Apps for a single merged session list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedConversationSummary {
    pub app_id: i64,
    pub account_id: i64,
    pub conversation_id: String,
    pub source: UnifiedConversationSource,
    pub peer_type: UnifiedConversationPeerType,
    pub peer_account_id: i64,
    pub latest_message_id: Option<i64>,
    pub latest_trace_id: Option<String>,
    pub updated_at: i64,
    pub unread_count: u32,
}

/// Lists normal IM and P2P conversations as one app-facing session list.
#[cfg(not(target_arch = "wasm32"))]
pub async fn list_unified_conversations<S, P>(
    sdk_storage: &S,
    p2p_storage: &P,
    account_id: i64,
    limit: usize,
) -> Result<Vec<UnifiedConversationSummary>>
where
    S: SdkStorage,
    P: P2pMessageStore,
{
    let mut conversations = list_im_conversations(sdk_storage, account_id, limit).await?;
    conversations.extend(list_p2p_conversations(p2p_storage, account_id).await?);
    conversations.sort_by(|left, right| {
        right.updated_at.cmp(&left.updated_at).then_with(|| {
            right
                .conversation_id
                .cmp(&left.conversation_id)
                .then_with(|| (right.source as u8).cmp(&(left.source as u8)))
        })
    });
    if limit > 0 {
        conversations.truncate(limit);
    }
    Ok(conversations)
}

/// Lists normal IM and P2P conversations as one app-facing session list.
#[cfg(target_arch = "wasm32")]
pub async fn list_unified_conversations<S, P>(
    sdk_storage: &S,
    p2p_storage: &P,
    account_id: i64,
    limit: usize,
) -> Result<Vec<UnifiedConversationSummary>>
where
    S: SdkStorage,
    P: P2pMessageStore,
{
    let mut conversations = list_im_conversations(sdk_storage, account_id, limit).await?;
    conversations.extend(list_p2p_conversations(p2p_storage, account_id).await?);
    conversations.sort_by(|left, right| {
        right.updated_at.cmp(&left.updated_at).then_with(|| {
            right
                .conversation_id
                .cmp(&left.conversation_id)
                .then_with(|| (right.source as u8).cmp(&(left.source as u8)))
        })
    });
    if limit > 0 {
        conversations.truncate(limit);
    }
    Ok(conversations)
}

#[cfg(not(target_arch = "wasm32"))]
async fn list_im_conversations<S>(
    storage: &S,
    account_id: i64,
    limit: usize,
) -> Result<Vec<UnifiedConversationSummary>>
where
    S: SdkStorage,
{
    let messages = storage.load_messages(account_id, limit.max(1_000)).await?;
    Ok(group_im_messages(
        storage.app_id(),
        account_id,
        messages.into_iter(),
    ))
}

#[cfg(target_arch = "wasm32")]
async fn list_im_conversations<S>(
    storage: &S,
    account_id: i64,
    limit: usize,
) -> Result<Vec<UnifiedConversationSummary>>
where
    S: SdkStorage,
{
    let messages = storage.load_messages(account_id, limit.max(1_000)).await?;
    Ok(group_im_messages(
        storage.app_id(),
        account_id,
        messages.into_iter(),
    ))
}

fn group_im_messages(
    app_id: i64,
    account_id: i64,
    messages: impl Iterator<Item = crate::messaging_client::Message>,
) -> Vec<UnifiedConversationSummary> {
    let mut grouped: HashMap<i64, UnifiedConversationSummary> = HashMap::new();
    for message in messages {
        let peer_account_id = if message.from_user == account_id {
            message.to_user
        } else {
            message.from_user
        };
        let unread_delta = u32::from(message.to_user == account_id && !message.is_read);
        let entry = grouped
            .entry(peer_account_id)
            .or_insert_with(|| UnifiedConversationSummary {
                app_id,
                account_id,
                conversation_id: format!("im:private:{peer_account_id}"),
                source: UnifiedConversationSource::Im,
                peer_type: UnifiedConversationPeerType::ImPrivate,
                peer_account_id,
                latest_message_id: None,
                latest_trace_id: None,
                updated_at: i64::MIN,
                unread_count: 0,
            });
        entry.unread_count = entry.unread_count.saturating_add(unread_delta);
        if message.timestamp >= entry.updated_at {
            entry.updated_at = message.timestamp;
            entry.latest_message_id = Some(message.id);
        }
    }
    grouped.into_values().collect()
}

#[cfg(not(target_arch = "wasm32"))]
async fn list_p2p_conversations<P>(
    storage: &P,
    account_id: i64,
) -> Result<Vec<UnifiedConversationSummary>>
where
    P: P2pMessageStore,
{
    map_p2p_conversations(storage.list_p2p_conversations(account_id, None).await?)
}

#[cfg(target_arch = "wasm32")]
async fn list_p2p_conversations<P>(
    storage: &P,
    account_id: i64,
) -> Result<Vec<UnifiedConversationSummary>>
where
    P: P2pMessageStore,
{
    map_p2p_conversations(storage.list_p2p_conversations(account_id, None).await?)
}

fn map_p2p_conversations(
    summaries: Vec<crate::p2p::P2pConversationSummary>,
) -> Result<Vec<UnifiedConversationSummary>> {
    Ok(summaries
        .into_iter()
        .map(|summary| UnifiedConversationSummary {
            app_id: summary.app_id,
            account_id: summary.account_id,
            conversation_id: summary.conversation_id,
            source: UnifiedConversationSource::P2p,
            peer_type: match summary.peer_type {
                P2pPeerType::Private => UnifiedConversationPeerType::P2pPrivate,
                P2pPeerType::Group => UnifiedConversationPeerType::P2pGroup,
            },
            peer_account_id: summary.peer_account_id,
            latest_message_id: None,
            latest_trace_id: Some(summary.latest_trace_id),
            updated_at: summary.updated_at,
            unread_count: summary.unread_count,
        })
        .collect())
}
