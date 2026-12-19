//! Validated canonical Wire2 history and durable range coverage for private messages.

use super::envelope_sync::{basic_chat_id, private_peer};
use super::storage::{Result, UpdatesStorage, UpdatesWriteBatch};
use crate::errors::SdkError;
use crate::wire2_config::EnvelopeSyncScope;
use im_protocol::protocol::{
    message_envelope, user, ConversationRef, MessageKey, MessagesGetHistoryRequest,
    MessagesGetHistoryResponse, StoredMessage, User, UserEmptyCtor,
};
use prost::Message;
use std::collections::BTreeSet;
use std::ops::RangeInclusive;

const META_POSITION: i64 = 0;

#[derive(Clone, PartialEq, Message)]
struct Coverage {
    #[prost(int64, tag = "1")]
    first: i64,
    #[prost(int64, tag = "2")]
    last: i64,
}

#[derive(Clone, PartialEq, Message)]
struct HistoryMeta {
    #[prost(int64, tag = "1")]
    head: i64,
    #[prost(message, repeated, tag = "2")]
    covered: Vec<Coverage>,
    #[prost(int64, tag = "3")]
    unresolved_reply_seq: i64,
}

impl HistoryMeta {
    /// Combines adjacent or overlapping intervals without inferring any missing positions.
    fn extend(&mut self, head: i64, spans: impl IntoIterator<Item = Coverage>) {
        self.head = self.head.max(head);
        self.covered.extend(spans);
        self.covered.sort_unstable_by_key(|span| span.first);
        let mut merged: Vec<Coverage> = Vec::with_capacity(self.covered.len());
        for span in self.covered.drain(..) {
            if let Some(last) = merged
                .last_mut()
                .filter(|last| span.first <= last.last.saturating_add(1))
            {
                last.last = last.last.max(span.last);
            } else {
                merged.push(span);
            }
        }
        self.covered = merged;
    }
}

#[derive(Debug, Clone, Copy)]
enum Position {
    Latest,
    Before(i64),
    After(i64),
    Around(i64),
}

struct Window {
    positions: RangeInclusive<i64>,
    limit: usize,
    ascending: bool,
}

#[derive(Clone, Copy, Default)]
pub(super) struct HistoryRevision {
    pub generation: u64,
    unresolved_reply_seq: i64,
}

impl Window {
    /// Creates the older half of a history query, starting from its upper edge.
    fn older(through: i64, limit: usize) -> Option<Self> {
        (through > 0 && limit > 0).then_some(Self {
            positions: 1..=through,
            limit,
            ascending: false,
        })
    }

    /// Creates the newer half of a query, starting just after its exclusive anchor.
    fn newer(after: i64, head: i64, limit: usize) -> Option<Self> {
        (head > after && limit > 0).then(|| Self {
            positions: (after + 1)..=head,
            limit,
            ascending: true,
        })
    }

    /// A full page verifies only the interval through its last scanned position.
    fn covered_by(&self, positions: &[i64]) -> Coverage {
        let mut span = Coverage {
            first: *self.positions.start(),
            last: *self.positions.end(),
        };
        if positions.len() == self.limit {
            if self.ascending {
                span.last = positions[0];
            } else {
                span.first = positions[positions.len() - 1];
            }
        }
        span
    }

    /// Finds the interval that starts at the requested edge and records whether it reaches the end.
    fn cached_range(&self, meta: &HistoryMeta) -> Option<(RangeInclusive<i64>, bool)> {
        let edge = if self.ascending {
            self.positions.start()
        } else {
            self.positions.end()
        };
        let spans = &meta.covered;
        let index = spans.partition_point(|span| span.last < *edge);
        let span = spans.get(index).filter(|span| span.first <= *edge)?;
        let first = span.first.max(*self.positions.start());
        let last = span.last.min(*self.positions.end());
        Some((
            first..=last,
            first == *self.positions.start() && last == *self.positions.end(),
        ))
    }
}

pub(super) struct HistoryQuery<'a> {
    owner_id: i64,
    conversation: &'a ConversationRef,
    target: HistoryTarget,
    position: Position,
    limit: usize,
}

enum HistoryTarget {
    Private(i64),
    BasicGroup(i64),
}

impl<'a> HistoryQuery<'a> {
    /// Uses the same full-width anchors and limits as the gateway's PLAIN history query.
    pub fn new(request: &'a MessagesGetHistoryRequest, owner_id: i64) -> Result<Self> {
        let conversation = request
            .conversation
            .as_ref()
            .ok_or_else(|| SdkError::invalid_input("canonical history requires a conversation"))?;
        let target = if let Some(peer_id) = private_peer(conversation, owner_id) {
            HistoryTarget::Private(peer_id)
        } else if let Some(group_id) = basic_chat_id(conversation).filter(|_| owner_id > 0) {
            HistoryTarget::BasicGroup(group_id)
        } else {
            return Err(SdkError::invalid_input(
                "canonical history requires an owned private conversation or a basic group",
            ));
        };
        if request.peer.is_some()
            || request.offset_id != 0
            || request.offset_date != 0
            || request.add_offset != 0
            || request.max_id != 0
            || request.min_id != 0
            || request.hash != 0
        {
            return Err(SdkError::invalid_input(
                "canonical history uses Wire2 conversation positions",
            ));
        }
        let position = match (
            request.before_conv_seq,
            request.after_conv_seq,
            request.around_conv_seq,
        ) {
            (0, 0, 0) => Position::Latest,
            (seq, 0, 0) if seq > 0 => Position::Before(seq),
            (0, seq, 0) if seq > 0 => Position::After(seq),
            (0, 0, seq) if seq > 0 => Position::Around(seq),
            _ => {
                return Err(SdkError::invalid_input(
                    "provide a single positive Wire2 history position",
                ))
            }
        };
        let limit = match request.limit {
            value if value < 0 => {
                return Err(SdkError::invalid_input(
                    "canonical history limit must be non-negative",
                ))
            }
            0 => 50,
            value => value.min(100) as usize,
        };
        Ok(Self {
            owner_id,
            conversation,
            target,
            position,
            limit,
        })
    }

    /// Selects the online group history path for this query.
    pub(super) fn group_id(&self) -> Option<i64> {
        match self.target {
            HistoryTarget::BasicGroup(id) => Some(id),
            HistoryTarget::Private(_) => None,
        }
    }

    /// Restricts range reads and writes to private history.
    fn private_id(&self) -> Result<i64> {
        match self.target {
            HistoryTarget::Private(id) => Ok(id),
            HistoryTarget::BasicGroup(_) => Err(SdkError::Config(
                "group history requires a fresh gateway response".into(),
            )),
        }
    }

    /// Validates the gateway page without retaining coverage across membership changes.
    pub(super) fn verify_group_page(&self, page: &MessagesGetHistoryResponse) -> Result<()> {
        self.verified_ranges(page).map(drop)
    }

    /// Describes the two possible scans in their final descending response order.
    fn windows(&self, head: i64) -> impl Iterator<Item = Window> {
        use Position::{After, Around, Before, Latest};
        let (newer, older) = match self.position {
            Latest => (None, Window::older(head, self.limit)),
            Before(seq) => (None, Window::older(head.min(seq - 1), self.limit)),
            After(seq) => (Window::newer(seq, head, self.limit), None),
            Around(seq) => (
                Window::newer(seq, head, self.limit / 2),
                Window::older(head.min(seq), self.limit.div_ceil(2)),
            ),
        };
        newer.into_iter().chain(older)
    }

    /// Validates the ordered page and derives coverage separately for each half.
    fn verified_ranges(&self, page: &MessagesGetHistoryResponse) -> Result<Vec<Coverage>> {
        if page.result.is_some()
            || page.e2ee_from_conv_seq != 0
            || page.top_conv_seq < 0
            || page.messages.len() > self.limit
            || !page.chats.is_empty()
        {
            return Err(invalid_page());
        }
        let positions = page
            .messages
            .iter()
            .map(|message| verified_position(message, self.conversation, self.owner_id))
            .collect::<Result<Vec<_>>>()?;
        if positions.windows(2).any(|pair| pair[0] <= pair[1]) {
            return Err(invalid_page());
        }
        let mut consumed = 0;
        let mut spans = Vec::new();
        for window in self.windows(page.top_conv_seq) {
            let length = positions[consumed..]
                .iter()
                .take_while(|seq| window.positions.contains(seq))
                .count();
            if length > window.limit {
                return Err(invalid_page());
            }
            spans.push(window.covered_by(&positions[consumed..consumed + length]));
            consumed += length;
        }
        if consumed != positions.len() {
            return Err(invalid_page());
        }
        Ok(spans)
    }

    /// Returns a full cache hit only when every required scan has sufficient coverage.
    pub async fn read(
        &self,
        storage: &dyn UpdatesStorage,
        scope: &EnvelopeSyncScope,
    ) -> Result<Option<MessagesGetHistoryResponse>> {
        let peer_id = self.private_id()?;
        let Some(meta) = load_meta(storage, scope, peer_id).await? else {
            return Ok(None);
        };
        let dialog_head = storage
            .get_envelope_dialog_record(scope, peer_id)
            .await?
            .and_then(|record| record.item)
            .map_or(0, |item| item.top_conv_seq);
        let head = meta.head.max(dialog_head);
        let mut messages = Vec::new();
        for window in self.windows(head) {
            let Some((positions, complete)) = window.cached_range(&meta) else {
                return Ok(None);
            };
            let mut rows = storage
                .read_envelope_history_records(
                    scope,
                    peer_id,
                    positions,
                    window.limit,
                    window.ascending,
                )
                .await?
                .iter()
                .map(|row| decode(row))
                .collect::<Result<Vec<_>>>()?;
            if rows.len() < window.limit && !complete {
                return Ok(None);
            }
            if window.ascending {
                rows.reverse();
            }
            messages.extend(rows);
        }
        Ok(Some(response(messages, head)))
    }

    /// Records the durable cache position observed before starting a history request.
    pub async fn revision(
        &self,
        storage: &dyn UpdatesStorage,
        scope: &EnvelopeSyncScope,
        generation: u64,
    ) -> Result<HistoryRevision> {
        let unresolved_reply_seq = load_meta(storage, scope, self.private_id()?)
            .await?
            .map_or(0, |meta| meta.unresolved_reply_seq);
        Ok(HistoryRevision {
            generation,
            unresolved_reply_seq,
        })
    }
}

/// Reconstructs the author references emitted by the current PLAIN history endpoint.
fn response(messages: Vec<StoredMessage>, head: i64) -> MessagesGetHistoryResponse {
    let users = messages
        .iter()
        .filter_map(|message| message.key.as_ref().map(|key| key.author_user_id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|id| User {
            kind: Some(user::Kind::UserEmpty(UserEmptyCtor { id })),
        })
        .collect();
    MessagesGetHistoryResponse {
        messages,
        users,
        top_conv_seq: head,
        ..Default::default()
    }
}

/// Creates a stable serialization error without including the received message body.
fn invalid_page() -> SdkError {
    SdkError::Serialization("invalid Wire2 history page or message".into())
}

/// Checks that a message belongs to this PLAIN conversation and the active reader.
fn verified_position(
    message: &StoredMessage,
    conversation: &ConversationRef,
    reader: i64,
) -> Result<i64> {
    let key = message.key.as_ref().ok_or_else(invalid_page)?;
    let envelope = message.envelope.as_ref().ok_or_else(invalid_page)?;
    let author_matches = if basic_chat_id(conversation).is_some() {
        key.author_user_id > 0
    } else {
        private_peer(conversation, key.author_user_id).is_some()
    };
    if key.conv_seq <= 0
        || key.random_id == 0
        || key.random_id != envelope.random_id
        || message.date_ms <= 0
        || envelope.version != 1
        || key.author_user_id != envelope.sender_user_id
        || !author_matches
        || message.out != (reader == key.author_user_id)
        || envelope.conversation.as_ref() != Some(conversation)
        || !matches!(envelope.payload, Some(message_envelope::Payload::Plain(_)))
        || message.annotations.as_ref().is_some_and(|annotations| {
            annotations.as_of_conv_seq < 0
                || annotations
                    .reaction_revision
                    .as_ref()
                    .is_some_and(|revision| {
                        !annotations.reactions.is_empty()
                            || !im_protocol::wire2::reactions::valid_revision(
                                revision,
                                key.conv_seq,
                            )
                    })
        })
    {
        return Err(invalid_page());
    }
    Ok(key.conv_seq)
}

/// Decodes a stored protobuf record shared across native and browser storage.
fn decode<T: Message + Default>(bytes: &[u8]) -> Result<T> {
    T::decode(bytes).map_err(|error| SdkError::Serialization(error.to_string()))
}

/// Opens the bounded metadata row, where sequence zero cannot collide with a message.
async fn load_meta(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    peer_id: i64,
) -> Result<Option<HistoryMeta>> {
    storage
        .read_envelope_history_records(scope, peer_id, META_POSITION..=META_POSITION, 1, true)
        .await?
        .first()
        .map(|row| decode(row))
        .transpose()
}

/// Returns the annotation position used for monotonic merges.
fn annotation_position(message: &StoredMessage) -> i64 {
    message
        .annotations
        .as_ref()
        .map_or(0, |annotations| annotations.as_of_conv_seq)
}

/// Checks any withdrawal marker before persisting a typed history row.
fn checked_withdrawal(message: &StoredMessage) -> Result<bool> {
    if message
        .annotations
        .as_ref()
        .is_some_and(|value| value.retracted_at_conv_seq != 0)
    {
        im_protocol::wire2::retraction::withdrawal_position(message)
            .map(|_| true)
            .ok_or_else(invalid_page)
    } else {
        Ok(false)
    }
}

/// Preserves message identity across edits and makes a scrubbed withdrawal terminal.
async fn upsert_message(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    peer_id: i64,
    position: i64,
    mut message: StoredMessage,
) -> Result<StoredMessage> {
    let incoming_withdrawal = checked_withdrawal(&message)?;
    let previous = storage
        .read_envelope_history_records(scope, peer_id, position..=position, 1, true)
        .await?;
    if let Some(row) = previous.first() {
        let saved: StoredMessage = decode(row)?;
        if saved.key != message.key || saved.date_ms != message.date_ms {
            return Err(invalid_page());
        }
        let saved_withdrawal = checked_withdrawal(&saved)?;
        if saved.envelope != message.envelope {
            use im_protocol::wire2::retraction::withdrawn_envelope;
            let same_original = if saved_withdrawal && !incoming_withdrawal {
                message.envelope.as_ref().map(withdrawn_envelope) == saved.envelope
            } else if incoming_withdrawal && !saved_withdrawal {
                saved.envelope.as_ref().map(withdrawn_envelope) == message.envelope
            } else {
                false
            };
            if !same_original {
                return Err(invalid_page());
            }
        }
        if saved_withdrawal {
            return Ok(saved);
        }
        if incoming_withdrawal {
            storage
                .save_envelope_history_record(scope, peer_id, position, &message.encode_to_vec())
                .await?;
            return Ok(message);
        }
        let saved_revision = saved.annotations.as_ref().map_or(0, |value| value.revision);
        let incoming_revision = message
            .annotations
            .as_ref()
            .map_or(0, |value| value.revision);
        let newest_edit = if saved_revision > incoming_revision {
            saved.annotations.as_ref()
        } else {
            message.annotations.as_ref()
        }
        .filter(|value| value.revision > 0)
        .map(|value| {
            (
                value.revision,
                value.edit_date_ms,
                value.edited_content.clone(),
            )
        });
        let newest_reaction = [message.annotations.as_ref(), saved.annotations.as_ref()]
            .into_iter()
            .flatten()
            .filter_map(|value| value.reaction_revision.as_ref())
            .max_by_key(|revision| revision.as_of_conv_seq)
            .cloned();

        if annotation_position(&saved) > annotation_position(&message)
            || (annotation_position(&saved) == annotation_position(&message)
                && message.annotations.is_none())
        {
            message.annotations = saved.annotations;
        }
        if let Some((revision, edit_date_ms, edited_content)) = newest_edit {
            let annotations = message.annotations.get_or_insert_with(Default::default);
            annotations.revision = revision;
            annotations.edit_date_ms = edit_date_ms;
            annotations.edited_content = edited_content;
        }
        if let Some(reaction_revision) = newest_reaction {
            message
                .annotations
                .get_or_insert_with(Default::default)
                .reaction_revision = Some(reaction_revision);
        }
    }
    storage
        .save_envelope_history_record(scope, peer_id, position, &message.encode_to_vec())
        .await?;
    Ok(message)
}

/// Updates a cached reply target once and reports whether its original row is available.
async fn apply_reply_to_target(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    peer_id: i64,
    target: &MessageKey,
    reply_seq: i64,
) -> Result<bool> {
    let position = target.conv_seq;
    let rows = storage
        .read_envelope_history_records(scope, peer_id, position..=position, 1, true)
        .await?;
    let Some(row) = rows.first() else {
        return Ok(false);
    };
    let mut original: StoredMessage = decode(row)?;
    if original.key.as_ref() != Some(target) {
        return Err(invalid_page());
    }
    if checked_withdrawal(&original)? {
        return Ok(true);
    }
    if reply_seq > annotation_position(&original) {
        let annotations = original.annotations.get_or_insert_with(Default::default);
        annotations.reply_count = annotations
            .reply_count
            .checked_add(1)
            .ok_or_else(invalid_page)?;
        annotations.as_of_conv_seq = reply_seq;
        storage
            .save_envelope_history_record(scope, peer_id, position, &original.encode_to_vec())
            .await?;
        tracing::debug!(
            app_id = scope.app_id,
            "merged reply count into scoped Wire2 history"
        );
    }
    Ok(true)
}

/// Stages one verified message and returns the merged record without filling intervening gaps.
pub(super) async fn apply_point(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    peer_id: i64,
    reader: i64,
    message: &StoredMessage,
    reply_target: Option<&MessageKey>,
) -> Result<StoredMessage> {
    if !storage.supports_envelope_history() {
        return Ok(message.clone());
    }
    let conversation = message
        .envelope
        .as_ref()
        .and_then(|envelope| envelope.conversation.as_ref())
        .ok_or_else(invalid_page)?;
    if private_peer(conversation, reader) != Some(peer_id) {
        return Err(invalid_page());
    }
    let position = verified_position(message, conversation, reader)?;
    let mut meta = load_meta(storage, scope, peer_id)
        .await?
        .unwrap_or_default();
    let message = upsert_message(storage, scope, peer_id, position, message.clone()).await?;
    if let Some(target) = reply_target {
        if !apply_reply_to_target(storage, scope, peer_id, target, position).await? {
            meta.unresolved_reply_seq = meta.unresolved_reply_seq.max(position);
        }
    }
    meta.extend(
        position,
        [Coverage {
            first: position,
            last: position,
        }],
    );
    storage
        .save_envelope_history_record(scope, peer_id, META_POSITION, &meta.encode_to_vec())
        .await?;
    Ok(message)
}

/// Retains a validated group update without inferring coverage for any adjacent positions.
pub(super) async fn apply_group_point(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    message: &super::types::LocalMessage,
    stored: &StoredMessage,
) -> Result<()> {
    if !storage.supports_envelope_history() {
        return Ok(());
    }
    // Positive scoped keys are the existing private namespace. Basic-group IDs are positive
    // on the wire, so negation preserves every group ID and cannot collide with a private peer.
    upsert_message(
        storage,
        scope,
        -message.peer_id,
        message.message_id,
        stored.clone(),
    )
    .await
    .map(|_| ())
}

/// Merges a revision with the scoped record without recounting replies or holes.
pub(super) async fn apply_message_revision(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    edit: &super::envelope_sync::CanonicalMessage,
) -> Result<StoredMessage> {
    if !storage.supports_envelope_history() {
        return Ok(edit.stored.clone());
    }
    let key = if edit.local.peer_type == super::types::CHAT_PEER_TYPE {
        -edit.local.peer_id
    } else {
        edit.local.peer_id
    };
    upsert_message(
        storage,
        scope,
        key,
        edit.local.message_id,
        edit.stored.clone(),
    )
    .await
}

pub(super) struct HistoryBatch {
    scope: EnvelopeSyncScope,
    peer_id: i64,
    spans: Vec<Coverage>,
    pub page: MessagesGetHistoryResponse,
    revision: HistoryRevision,
}

impl HistoryBatch {
    /// Builds a batch only after the complete network page passes validation.
    pub fn new(
        scope: &EnvelopeSyncScope,
        query: &HistoryQuery<'_>,
        page: MessagesGetHistoryResponse,
        revision: HistoryRevision,
    ) -> Result<Self> {
        let spans = query.verified_ranges(&page)?;
        Ok(Self {
            scope: scope.clone(),
            peer_id: query.private_id()?,
            spans,
            page,
            revision,
        })
    }
}

#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
impl UpdatesWriteBatch for HistoryBatch {
    /// Commits preserved message rows and coverage in one transaction without changing PTS or SEQ.
    async fn apply(&mut self, storage: &dyn UpdatesStorage) -> Result<()> {
        require_ready_generation(storage, &self.scope, self.revision.generation).await?;
        let mut meta = load_meta(storage, &self.scope, self.peer_id)
            .await?
            .unwrap_or_default();
        if meta.unresolved_reply_seq != self.revision.unresolved_reply_seq {
            return Err(crate::SdkError::operation_cancelled());
        }
        let mut messages = Vec::with_capacity(self.page.messages.len());
        for message in std::mem::take(&mut self.page.messages) {
            let position = message.key.as_ref().ok_or_else(invalid_page)?.conv_seq;
            messages
                .push(upsert_message(storage, &self.scope, self.peer_id, position, message).await?);
        }
        meta.extend(self.page.top_conv_seq, std::mem::take(&mut self.spans));
        storage
            .save_envelope_history_record(
                &self.scope,
                self.peer_id,
                META_POSITION,
                &meta.encode_to_vec(),
            )
            .await?;
        self.page.messages = messages;
        Ok(())
    }
}

/// Prevents an earlier in-flight page or a racing read from repopulating a reset cache.
pub(super) async fn require_ready_generation(
    storage: &dyn UpdatesStorage,
    scope: &EnvelopeSyncScope,
    generation: u64,
) -> Result<()> {
    let ready = storage
        .get_envelope_dialog_record(scope, super::dialog_snapshot::PROGRESS_KEY)
        .await?
        .is_some_and(|progress| {
            progress.generation == generation && progress.ready_cursor().is_some()
        });
    if ready {
        Ok(())
    } else {
        Err(crate::SdkError::operation_cancelled())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::updates::native_storage::RusqliteUpdatesStorage;
    use im_protocol::protocol::{
        ConversationKind, MessageAnnotations, MessageEnvelope, MessageKey,
    };

    const HEAD: i64 = (1 << 53) + 11;

    /// Creates a typed fixture for the same authenticated reader and conversation.
    fn message(position: i64, as_of: i64) -> StoredMessage {
        StoredMessage {
            key: Some(MessageKey {
                conv_seq: position,
                author_user_id: 3,
                random_id: position,
            }),
            date_ms: 10,
            envelope: Some(MessageEnvelope {
                version: 1,
                conversation: request().conversation,
                random_id: position,
                sender_user_id: 3,
                payload: Some(message_envelope::Payload::Plain(Default::default())),
                ..Default::default()
            }),
            annotations: Some(MessageAnnotations {
                as_of_conv_seq: as_of,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    /// Returns the default private history query for user 8.
    fn request() -> MessagesGetHistoryRequest {
        MessagesGetHistoryRequest {
            conversation: Some(ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: 3,
                user_hi: 8,
                id: 0,
            }),
            limit: 2,
            ..Default::default()
        }
    }

    /// Creates an isolated SQLite cache and its authenticated scope.
    async fn cache() -> (RusqliteUpdatesStorage, EnvelopeSyncScope) {
        let storage = RusqliteUpdatesStorage::open_with_app_id(":memory:", 91).unwrap();
        let scope = EnvelopeSyncScope {
            app_id: 91,
            account_ref: "reader".into(),
            device_ref: "device".into(),
        };
        storage
            .save_envelope_dialog_record(&scope, 0, &Default::default())
            .await
            .unwrap();
        (storage, scope)
    }

    /// An after page only verifies the gap through the furthest returned sequence.
    #[tokio::test]
    async fn should_reuse_a_sparse_forward_range_without_hiding_a_later_gap() {
        let (store, scope) = cache().await;
        let request = MessagesGetHistoryRequest {
            after_conv_seq: HEAD - 8,
            ..request()
        };
        let forward = HistoryQuery::new(&request, 8).unwrap();
        let messages = vec![message(HEAD - 3, 0), message(HEAD - 5, 0)];
        let page = MessagesGetHistoryResponse {
            messages: messages.clone(),
            top_conv_seq: HEAD,
            ..Default::default()
        };
        let mut batch =
            HistoryBatch::new(&scope, &forward, page, HistoryRevision::default()).unwrap();
        assert!(store.try_commit_batch(&mut batch).await.unwrap());
        assert_eq!(
            forward
                .read(&store, &scope)
                .await
                .unwrap()
                .unwrap()
                .messages,
            messages
        );
        let around = MessagesGetHistoryRequest {
            after_conv_seq: 0,
            around_conv_seq: HEAD - 4,
            ..request
        };
        let around = HistoryQuery::new(&around, 8).unwrap();
        assert_eq!(
            around.read(&store, &scope).await.unwrap().unwrap().messages,
            messages
        );
        let latest = MessagesGetHistoryRequest {
            limit: 1,
            ..self::request()
        };
        assert!(HistoryQuery::new(&latest, 8)
            .unwrap()
            .read(&store, &scope)
            .await
            .unwrap()
            .is_none());
        let beyond = MessagesGetHistoryRequest {
            after_conv_seq: i64::MAX,
            ..latest
        };
        assert!(HistoryQuery::new(&beyond, 8)
            .unwrap()
            .read(&store, &scope)
            .await
            .unwrap()
            .unwrap()
            .messages
            .is_empty());
    }

    /// Rejects foreign or unordered pages and rolls back a conflicting immutable message.
    #[tokio::test]
    async fn should_reject_invalid_pages_and_preserve_newer_annotations() {
        let (store, scope) = cache().await;
        let request = request();
        let query = HistoryQuery::new(&request, 8).unwrap();
        let newest = message(HEAD - 1, HEAD + 10);
        apply_point(&store, &scope, 3, 8, &newest, None)
            .await
            .unwrap();
        let mut wrong = message(HEAD, 0);
        wrong.out = true;
        for messages in [vec![wrong], vec![newest.clone(), message(HEAD, 0)]] {
            let page = MessagesGetHistoryResponse {
                messages,
                top_conv_seq: HEAD,
                ..Default::default()
            };
            assert!(HistoryBatch::new(&scope, &query, page, HistoryRevision::default()).is_err());
        }
        let mut changed = newest.clone();
        changed.date_ms += 1;
        let page = |older| MessagesGetHistoryResponse {
            messages: vec![message(HEAD, 0), older],
            top_conv_seq: HEAD,
            ..Default::default()
        };
        let mut invalid =
            HistoryBatch::new(&scope, &query, page(changed), HistoryRevision::default()).unwrap();
        assert!(store.try_commit_batch(&mut invalid).await.is_err());
        assert!(store
            .read_envelope_history_records(&scope, 3, HEAD..=HEAD, 1, true)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            load_meta(&store, &scope, 3).await.unwrap().unwrap().head,
            HEAD - 1
        );

        let mut older_annotations = HistoryBatch::new(
            &scope,
            &query,
            page(message(HEAD - 1, 0)),
            HistoryRevision::default(),
        )
        .unwrap();
        assert!(store
            .try_commit_batch(&mut older_annotations)
            .await
            .unwrap());
        assert_eq!(older_annotations.page.messages[1], newest);
        assert_eq!(
            query.read(&store, &scope).await.unwrap().unwrap().messages[1],
            newest
        );
    }

    /// An overlapping history page must never put the original plaintext back after withdrawal.
    #[tokio::test]
    async fn should_preserve_a_full_width_withdrawal_over_late_history() {
        let position = HEAD - 4;
        let original = message(position, 0);
        let mut withdrawn = original.clone();
        withdrawn.envelope = withdrawn
            .envelope
            .as_ref()
            .map(im_protocol::wire2::retraction::withdrawn_envelope);
        withdrawn.annotations = Some(MessageAnnotations {
            retracted_at_conv_seq: HEAD,
            ..Default::default()
        });
        let (store, scope) = cache().await;
        upsert_message(&store, &scope, 3, position, original.clone())
            .await
            .unwrap();
        assert_eq!(
            upsert_message(&store, &scope, 3, position, withdrawn.clone())
                .await
                .unwrap(),
            withdrawn
        );
        assert_eq!(
            upsert_message(&store, &scope, 3, position, original)
                .await
                .unwrap(),
            withdrawn
        );
    }

    /// A cached reply can be ahead of an in-flight edit and must not erase its content revision.
    #[tokio::test]
    async fn should_merge_newer_text_edit_and_newer_reply_annotations_in_both_orders() {
        let target = HEAD - 4;
        let edit_content = im_protocol::protocol::MessageContent {
            kind: Some(im_protocol::protocol::message_content::Kind::Text(
                im_protocol::protocol::TextContent {
                    text: "corrected".into(),
                    ..Default::default()
                },
            )),
            ..Default::default()
        };
        let mut edited = message(target, HEAD - 2);
        let annotations = edited.annotations.as_mut().unwrap();
        annotations.edited_content = Some(edit_content.clone());
        annotations.edit_date_ms = 20;
        annotations.revision = 1;
        let mut replied = message(target, HEAD);
        replied.annotations.as_mut().unwrap().reply_count = 1;

        for peer_id in [3, -3] {
            for (first, second) in [(&edited, &replied), (&replied, &edited)] {
                let (store, scope) = cache().await;
                upsert_message(&store, &scope, peer_id, target, first.clone())
                    .await
                    .unwrap();
                let merged = upsert_message(&store, &scope, peer_id, target, second.clone())
                    .await
                    .unwrap();
                let annotations = merged.annotations.unwrap();
                assert_eq!(annotations.edited_content.as_ref(), Some(&edit_content));
                assert_eq!(annotations.edit_date_ms, 20);
                assert_eq!(annotations.revision, 1);
                assert_eq!(annotations.as_of_conv_seq, HEAD);
                assert_eq!(annotations.reply_count, 1);
            }
        }
    }

    /// Removes the last reaction and keeps that revision when separately ordered history arrives.
    #[tokio::test]
    async fn should_preserve_the_newest_reaction_snapshot_across_history_merges() {
        use im_protocol::protocol::{
            message_content, MessageContent, MessageReactionRevision, ReactionSummary, TextContent,
        };
        let target = HEAD - 5;
        let original = |as_of| {
            let mut message = message(target, as_of);
            message.envelope.as_mut().unwrap().payload =
                Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: "原消息".into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                }));
            message
        };
        let mut added = original(0);
        added
            .annotations
            .get_or_insert_with(Default::default)
            .reaction_revision = Some(MessageReactionRevision {
            as_of_conv_seq: HEAD - 3,
            results: vec![ReactionSummary {
                emoji: "👍".into(),
                count: 1,
                chosen: true,
                recent_user_ids: vec![3],
            }],
        });
        let mut removed = original(0);
        removed
            .annotations
            .get_or_insert_with(Default::default)
            .reaction_revision = Some(MessageReactionRevision {
            as_of_conv_seq: HEAD - 2,
            results: Vec::new(),
        });
        let mut reply = original(HEAD);
        reply.annotations.as_mut().unwrap().reply_count = 1;

        for order in [[&added, &reply, &removed], [&removed, &reply, &added]] {
            let (store, scope) = cache().await;
            for update in &order[..2] {
                upsert_message(&store, &scope, 3, target, (*update).clone())
                    .await
                    .unwrap();
            }
            let row = upsert_message(&store, &scope, 3, target, order[2].clone())
                .await
                .unwrap();
            let local =
                super::super::envelope_sync::decode_plain_content(&row, scope.app_id, Some(8))
                    .expect("the merged view remains eligible for live account PTS");
            assert_eq!(local.message_text.as_deref(), Some("原消息"));
            let merged = row.annotations.unwrap();
            assert_eq!(merged.reply_count, 1);
            assert_eq!(merged.as_of_conv_seq, HEAD);
            let reactions = merged
                .reaction_revision
                .expect("the last removal remains versioned");
            assert_eq!(reactions.as_of_conv_seq, HEAD - 2);
            assert!(reactions.results.is_empty());
        }
    }

    /// Counts a reply once when a snapshot and the live update arrive in either order.
    #[tokio::test]
    async fn should_merge_a_reply_with_an_authoritative_snapshot_in_both_orders() {
        let request = MessagesGetHistoryRequest {
            before_conv_seq: HEAD,
            limit: 1,
            ..request()
        };
        let query = HistoryQuery::new(&request, 8).unwrap();
        let original = message(HEAD - 1, 0);
        let reply = message(HEAD, 0);
        let mut annotated = original.clone();
        let annotations = annotated.annotations.as_mut().unwrap();
        annotations.reply_count = 1;
        annotations.as_of_conv_seq = HEAD;

        for snapshot_arrives_first in [true, false] {
            let (store, scope) = cache().await;
            let page = MessagesGetHistoryResponse {
                messages: vec![annotated.clone()],
                top_conv_seq: HEAD,
                ..Default::default()
            };
            let mut snapshot =
                HistoryBatch::new(&scope, &query, page, HistoryRevision::default()).unwrap();
            apply_point(&store, &scope, 3, 8, &original, None)
                .await
                .unwrap();
            if snapshot_arrives_first {
                assert!(store.try_commit_batch(&mut snapshot).await.unwrap());
            }
            for _ in 0..2 {
                apply_point(&store, &scope, 3, 8, &reply, original.key.as_ref())
                    .await
                    .unwrap();
            }
            if !snapshot_arrives_first {
                assert!(store.try_commit_batch(&mut snapshot).await.unwrap());
            }
            assert_eq!(
                query.read(&store, &scope).await.unwrap().unwrap().messages,
                [annotated.clone()]
            );
        }
    }

    /// Cancels an older in-flight page if its absent original gained a reply during the request.
    #[tokio::test]
    async fn should_cancel_an_older_page_after_a_reply_to_an_uncached_message() {
        let (store, scope) = cache().await;
        let request = MessagesGetHistoryRequest {
            before_conv_seq: HEAD,
            limit: 1,
            ..request()
        };
        let query = HistoryQuery::new(&request, 8).unwrap();
        let original = message(HEAD - 1, 0);
        let reply = message(HEAD, 0);
        let mut page = MessagesGetHistoryResponse {
            messages: vec![original.clone()],
            top_conv_seq: HEAD - 1,
            ..Default::default()
        };
        let revision = query.revision(&store, &scope, 0).await.unwrap();
        let mut stale = HistoryBatch::new(&scope, &query, page.clone(), revision).unwrap();
        apply_point(&store, &scope, 3, 8, &reply, original.key.as_ref())
            .await
            .unwrap();
        assert!(matches!(
            store.try_commit_batch(&mut stale).await,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));
        assert!(query.read(&store, &scope).await.unwrap().is_none());

        let annotations = page.messages[0].annotations.as_mut().unwrap();
        annotations.reply_count = 1;
        annotations.as_of_conv_seq = HEAD;
        page.top_conv_seq = HEAD;
        let revision = query.revision(&store, &scope, 0).await.unwrap();
        let mut refreshed = HistoryBatch::new(&scope, &query, page.clone(), revision).unwrap();
        assert!(store.try_commit_batch(&mut refreshed).await.unwrap());
        assert_eq!(
            query.read(&store, &scope).await.unwrap().unwrap().messages,
            page.messages
        );
    }

    /// Rejects a page prepared before the reset even after the next snapshot is ready.
    #[tokio::test]
    async fn should_cancel_a_page_from_an_earlier_history_generation() {
        use super::super::envelope_reset::InvalidateCache;
        use super::super::types::{EnvelopeDialogRecord, LocalUpdatesState};

        let (store, scope) = cache().await;
        store
            .save_envelope_sync_state(
                &scope,
                &LocalUpdatesState {
                    app_id: scope.app_id,
                    pts: 19,
                    qts: 5,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let request = request();
        let query = HistoryQuery::new(&request, 8).unwrap();
        let page = MessagesGetHistoryResponse {
            messages: vec![message(HEAD, 0)],
            top_conv_seq: HEAD,
            ..Default::default()
        };
        let mut in_flight =
            HistoryBatch::new(&scope, &query, page, HistoryRevision::default()).unwrap();
        assert!(store
            .try_commit_owned_batch(Box::new(InvalidateCache {
                scope: scope.clone()
            }))
            .await
            .unwrap());
        store
            .save_envelope_dialog_record(
                &scope,
                0,
                &EnvelopeDialogRecord {
                    generation: 1,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            store.try_commit_batch(&mut in_flight).await,
            Err(crate::SdkError {
                diagnostic: crate::SdkErrorKind::OperationCancelled,
                ..
            })
        ));
        assert!(load_meta(&store, &scope, 3).await.unwrap().is_none());
    }
}
