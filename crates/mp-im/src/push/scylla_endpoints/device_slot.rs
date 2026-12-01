//! Durable current-token publication and repair for one Scylla device slot.

use super::{
    endpoint_from_row, endpoint_matches_owner_scope, lwt_backoff, outbox_kind_name, query,
    scylla_timestamp, DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointOutboxKind,
    DeviceTokenEndpointOwnerScope, EndpointMutationIntent, EndpointStoreError, LwtOutcome,
    ReadyIntentExecution, RegisterDeviceTokenEndpoint, ScyllaDeviceTokenEndpoints,
    INTENT_CANCELLED, INTENT_COMPLETED, LWT_MAX_ATTEMPTS, OUTBOX_ROW_KIND,
};
use chrono::{DateTime, Utc};
use scylla::statement::{unprepared::Statement, Consistency};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

/// Unique publication scope. Accounts share the device's provider and environment slot.
struct SlotKey {
    tenant_id: Uuid,
    app_id: i64,
    device_id: i64,
    token_type: i32,
    app_sandbox: bool,
}

impl SlotKey {
    /// Make a physical key in this slot's tenant, application and push environment.
    fn endpoint_key(&self, token_hash: String) -> DeviceTokenEndpointKey {
        DeviceTokenEndpointKey {
            tenant_id: self.tenant_id,
            app_id: self.app_id,
            token_type: self.token_type,
            app_sandbox: self.app_sandbox,
            token_hash,
        }
    }
}

/// Immutable candidate stored before the physical aggregate can change.
#[derive(Clone, Serialize, Deserialize)]
enum Candidate {
    Existing(DeviceTokenEndpoint),
    Mutation(Box<EndpointMutationIntent>),
}

impl Candidate {
    /// Return the physical version intended for this publication.
    fn target(&self) -> &DeviceTokenEndpoint {
        match self {
            Self::Existing(endpoint) => endpoint,
            Self::Mutation(intent) => &intent.target,
        }
    }

    /// Read the candidate's prior visible aggregate while publication is pending.
    fn previous(&self) -> Option<&DeviceTokenEndpoint> {
        match self {
            Self::Existing(endpoint) => Some(endpoint),
            Self::Mutation(intent) => intent.previous.as_ref(),
        }
    }

    /// Keep staged owners hidden and honor an independent, newer physical revocation.
    fn previous_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
        live: &DeviceTokenEndpoint,
    ) -> Option<DeviceTokenEndpoint> {
        let previous = self.previous()?;
        if live == self.target() {
            return Some(previous.clone());
        }
        endpoint_matches_owner_scope(scope, previous).then(|| live.clone())
    }

    /// Identify this immutable attempt across cooperating requests.
    fn same_attempt(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Existing(left), Self::Existing(right)) => left == right,
            (Self::Mutation(left), Self::Mutation(right)) => left.intent_id == right.intent_id,
            _ => false,
        }
    }
}

/// The cleanup event ID is committed with publication so another process can recover it.
#[derive(Clone, Serialize, Deserialize)]
struct PriorToken {
    hash: String,
    event_id: Uuid,
}

/// Slot revisions order preparation, publication and cleanup across physical partitions.
#[derive(Clone, Default, Serialize, Deserialize)]
struct SlotState {
    current: Option<String>,
    pending: Option<Candidate>,
    cleanup: Vec<PriorToken>,
}

struct SlotSnapshot {
    revision: Uuid,
    state: SlotState,
}

impl ScyllaDeviceTokenEndpoints {
    /// Install the checked-in slot migration for databases bootstrapped by the repository.
    pub(super) async fn init_device_slot_schema(&self) -> Result<(), EndpointStoreError> {
        let migration = include_str!(
            "../../../scylla/migrations/2026-11-27-000036_create_device_token_slots/up.scylla.cql"
        );
        for ddl in migration
            .split(';')
            .map(str::trim)
            .filter(|ddl| !ddl.is_empty())
        {
            self.session.query_unpaged(ddl, &[]).await?;
        }
        Ok(())
    }

    /// Read every provider and environment slot at one Paxos point for this device.
    async fn device_slots(
        &self,
        tenant_id: Uuid,
        app_id: i64,
        device_id: i64,
    ) -> Result<BTreeMap<(i32, bool), SlotSnapshot>, EndpointStoreError> {
        let mut statement = Statement::new(
            "SELECT token_type, app_sandbox, revision, state \
             FROM device_token_endpoint_device_slot WHERE tenant_id = ? AND app_id = ? AND device_id = ?",
        );
        statement.set_consistency(Consistency::Serial);
        self.session
            .query_unpaged(statement, (tenant_id, app_id, device_id))
            .await?
            .into_rows_result()
            .map_err(query)?
            .rows::<(i32, bool, Uuid, Vec<u8>)>()
            .map_err(query)?
            .map(|row| {
                let (token_type, sandbox, revision, encoded) = row.map_err(query)?;
                let state = bincode::deserialize(&encoded).map_err(query)?;
                Ok(((token_type, sandbox), SlotSnapshot { revision, state }))
            })
            .collect()
    }

    /// Read one slot using the same Paxos consistency as the owner read path.
    async fn device_slot(&self, key: &SlotKey) -> Result<Option<SlotSnapshot>, EndpointStoreError> {
        Ok(self
            .device_slots(key.tenant_id, key.app_id, key.device_id)
            .await?
            .remove(&(key.token_type, key.app_sandbox)))
    }

    /// Attempt one revision change. The outer workflow resolves rejected or unknown writes by reading back.
    async fn write_slot(
        &self,
        key: &SlotKey,
        expected: Option<Uuid>,
        state: &SlotState,
    ) -> Result<LwtOutcome, EndpointStoreError> {
        let encoded = bincode::serialize(state).map_err(query)?;
        let revision = Uuid::new_v4();
        if let Some(expected) = expected {
            self.try_lwt(
                "UPDATE device_token_endpoint_device_slot SET revision = ?, state = ? \
                 WHERE tenant_id = ? AND app_id = ? AND device_id = ? AND token_type = ? AND app_sandbox = ? \
                 IF revision = ?",
                (revision, encoded, key.tenant_id, key.app_id, key.device_id, key.token_type, key.app_sandbox, expected),
            ).await
        } else {
            self.try_lwt(
                "INSERT INTO device_token_endpoint_device_slot \
                 (tenant_id, app_id, device_id, token_type, app_sandbox, revision, state) \
                 VALUES (?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                (
                    key.tenant_id,
                    key.app_id,
                    key.device_id,
                    key.token_type,
                    key.app_sandbox,
                    revision,
                    encoded,
                ),
            )
            .await
        }
    }

    /// Find all previous hashes, including legacy accounts outside the registration snapshot.
    async fn prior_slot_tokens(
        &self,
        slot: &SlotKey,
        state: &SlotState,
        target: &str,
    ) -> Result<Vec<PriorToken>, EndpointStoreError> {
        let result = self.session.query_unpaged(
            "SELECT token_hash FROM device_token_endpoint_owner_by_device \
             WHERE tenant_id = ? AND app_id = ? AND device_id = ? AND token_type = ? AND app_sandbox = ?",
            (slot.tenant_id, slot.app_id, slot.device_id, slot.token_type, slot.app_sandbox),
        ).await?;
        let mut hashes = result
            .into_rows_result()
            .map_err(query)?
            .rows::<(String,)>()
            .map_err(query)?
            .map(|row| row.map(|(hash,)| hash))
            .collect::<Result<BTreeSet<_>, _>>()
            .map_err(query)?;
        hashes.extend(state.current.iter().cloned());
        hashes.remove(target);
        Ok(hashes
            .into_iter()
            .map(|hash| PriorToken {
                hash,
                event_id: Uuid::new_v4(),
            })
            .collect())
    }

    /// Validate a new candidate against the physical endpoint before claiming the slot.
    async fn prepare_slot_candidate(
        &self,
        request: &RegisterDeviceTokenEndpoint,
    ) -> Result<Candidate, EndpointStoreError> {
        let current = self.endpoint_after_recovery(&request.key).await?;
        if request.expected_version.is_some_and(|expected| {
            current
                .as_ref()
                .is_none_or(|endpoint| endpoint.version != expected)
        }) {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
        if let Some(endpoint) = current.as_ref() {
            if endpoint
                .owner_snapshot
                .iter()
                .any(|owner| owner.device_id != request.caller.device_id)
            {
                return Err(EndpointStoreError::Validation(
                    "device-token endpoint belongs to a different device".into(),
                ));
            }
            if endpoint.encrypted_token == request.encrypted_token
                && endpoint.token_key_version == request.token_key_version
                && endpoint.encrypted_secret == request.encrypted_secret
                && endpoint.secret_key_version == request.secret_key_version
                && endpoint.no_muted == request.no_muted
                && endpoint.owner_snapshot == request.owner_snapshot
            {
                return Ok(Candidate::Existing(endpoint.clone()));
            }
            if request.expected_version.is_none() {
                return Err(EndpointStoreError::Validation(
                    "endpoint version conflict".into(),
                ));
            }
        }
        Ok(Candidate::Mutation(Box::new(
            self.prepare_registration(request.clone(), current).await?,
        )))
    }

    /// Resume a prepared candidate using its immutable physical version and intent.
    async fn install_slot_candidate(
        &self,
        candidate: &Candidate,
    ) -> Result<(), EndpointStoreError> {
        if let Candidate::Mutation(intent) = candidate {
            self.begin_mutation_intent(intent).await?;
            let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
            if phase != INTENT_COMPLETED {
                match self.execute_ready_intent(intent).await? {
                    ReadyIntentExecution::Completed(_) => {}
                    ReadyIntentExecution::Superseded(_) => {
                        self.recover_mutation_intent(intent.intent_id).await?
                    }
                }
            }
        }
        Ok(())
    }

    /// Publish a prepared candidate in one device-partition CAS.
    async fn publish_slot(
        &self,
        key: &SlotKey,
        snapshot: &SlotSnapshot,
        candidate: &Candidate,
    ) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
        if let Err(error) = self.install_slot_candidate(candidate).await {
            if let Candidate::Mutation(intent) = candidate {
                let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
                if phase == INTENT_CANCELLED {
                    let mut abandoned = snapshot.state.clone();
                    abandoned.pending = None;
                    self.write_slot(key, Some(snapshot.revision), &abandoned)
                        .await?;
                }
            }
            return Err(error);
        }
        let target = candidate.target();
        let Some(current) = self.endpoint_after_recovery(&target.key).await? else {
            return self.abandon_stale_slot_candidate(key, snapshot).await;
        };
        if current != *target {
            return self.abandon_stale_slot_candidate(key, snapshot).await;
        }
        let cleanup = self
            .prior_slot_tokens(key, &snapshot.state, &current.key.token_hash)
            .await?;
        let published = SlotState {
            current: Some(current.key.token_hash.clone()),
            pending: None,
            cleanup,
        };
        let outcome = self
            .write_slot(key, Some(snapshot.revision), &published)
            .await?;
        if outcome == LwtOutcome::Applied {
            tracing::debug!(
                app_id = key.app_id,
                token_type = key.token_type,
                version = current.version,
                "published current Scylla IM device token"
            );
            Ok(Some(current))
        } else {
            Ok(None)
        }
    }

    /// Discard a candidate superseded by an independent physical endpoint operation.
    async fn abandon_stale_slot_candidate(
        &self,
        key: &SlotKey,
        snapshot: &SlotSnapshot,
    ) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
        let mut state = snapshot.state.clone();
        state.pending = None;
        if self
            .write_slot(key, Some(snapshot.revision), &state)
            .await?
            == LwtOutcome::Applied
        {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
        Ok(None)
    }

    /// Follow the physical partition's write order for events without retired key versions.
    async fn legacy_retired_key_versions(
        &self,
        key: &DeviceTokenEndpointKey,
        removed_at: i64,
    ) -> Result<Option<(u32, Option<u32>)>, EndpointStoreError> {
        let result = self.session.query_unpaged(
            "SELECT event_id, event_kind, event_version, writetime(event_version) \
             FROM device_token_endpoint_aggregate \
             WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ?",
            (key.tenant_id, key.app_id, key.token_type, key.app_sandbox, key.token_hash.as_str(), OUTBOX_ROW_KIND),
        ).await?.into_rows_result().map_err(query)?;
        let material_kinds = [
            DeviceTokenEndpointOutboxKind::Registered,
            DeviceTokenEndpointOutboxKind::OwnerSetReplaced,
            DeviceTokenEndpointOutboxKind::Reencrypted,
        ]
        .map(outbox_kind_name);
        let mut previous = None;
        for row in result.rows::<(Uuid, String, i64, i64)>().map_err(query)? {
            let (event_id, kind, version, written_at) = row.map_err(query)?;
            if written_at < removed_at
                && material_kinds.contains(&kind.as_str())
                && previous.is_none_or(|(_, _, latest)| written_at > latest)
            {
                previous = Some((event_id, version, written_at));
            }
        }
        let Some((event_id, version, _)) = previous else {
            return Ok(None);
        };
        if self.mutation_intent_payload(event_id).await?.is_none() {
            return Ok(None);
        }
        let (_, intent) = self.load_mutation_intent(event_id).await?;
        if &intent.target.key != key || i64::try_from(intent.target.version).ok() != Some(version) {
            return Err(EndpointStoreError::Serialization(
                "retired endpoint intent does not match its history".into(),
            ));
        }
        Ok(Some((
            intent.target.token_key_version,
            intent.target.secret_key_version,
        )))
    }

    /// Replay a removal's key-reference cleanup using its durable physical version.
    async fn repair_retired_key_references(
        &self,
        key: &DeviceTokenEndpointKey,
        event_version: i64,
        written_at: i64,
        token_version: Option<i64>,
        secret_version: Option<i64>,
    ) -> Result<(), EndpointStoreError> {
        let version = u64::try_from(event_version).map_err(|_| {
            EndpointStoreError::Serialization("invalid endpoint retirement version".into())
        })?;
        let parse = |value| {
            u32::try_from(value).map_err(|_| {
                EndpointStoreError::Serialization("invalid retired endpoint key version".into())
            })
        };
        let keys = match token_version {
            Some(token) => Some((parse(token)?, secret_version.map(parse).transpose()?)),
            None => self.legacy_retired_key_versions(key, written_at).await?,
        };
        if let Some((token, secret)) = keys {
            self.remove_retired_key_references(key, version, token, secret)
                .await?;
            tracing::debug!(
                app_id = key.app_id,
                version,
                "reconciled retired Scylla device-token references"
            );
        }
        Ok(())
    }

    /// Finish a published removal, including a crash after the physical LWT and before projection.
    async fn repair_slot_cleanup(
        &self,
        slot: &SlotKey,
        snapshot: &SlotSnapshot,
        prior: &PriorToken,
    ) -> Result<(), EndpointStoreError> {
        let key = slot.endpoint_key(prior.hash.clone());
        let event = self.session.query_unpaged(
            "SELECT due_at, event_kind, event_version, writetime(event_version), token_key_version, secret_key_version \
             FROM device_token_endpoint_aggregate \
             WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? \
             AND row_kind = ? AND row_id = ?",
            (key.tenant_id, key.app_id, key.token_type, key.app_sandbox, key.token_hash.as_str(), OUTBOX_ROW_KIND, prior.event_id),
        ).await?.into_rows_result().map_err(query)?
            .maybe_first_row::<(Option<DateTime<Utc>>, String, i64, i64, Option<i64>, Option<i64>)>().map_err(query)?;
        if let Some((due_at, kind, version, written_at, token_key_version, secret_key_version)) =
            event
        {
            if kind == outbox_kind_name(DeviceTokenEndpointOutboxKind::EndpointRemoved) {
                self.repair_retired_key_references(
                    &key,
                    version,
                    written_at,
                    token_key_version,
                    secret_key_version,
                )
                .await?;
            }
            if let Some(due_at) = due_at {
                self.write_outbox_locators(&key, prior.event_id, due_at)
                    .await?;
            }
        } else if let Some(current) = self.endpoint_after_recovery(&key).await? {
            let mut remaining = current.owner_snapshot.clone();
            remaining.retain(|owner| owner.device_id != slot.device_id);
            if remaining != current.owner_snapshot {
                // Recheck the slot AFTER reading the physical generation. A resumed worker may
                // already have published another registration of this same hash.
                let revision = self
                    .device_slot(slot)
                    .await?
                    .map(|current| current.revision);
                if revision != Some(snapshot.revision) {
                    return Ok(());
                }
                match self
                    .persist_owner_reduction(
                        &current,
                        &remaining,
                        prior.event_id,
                        scylla_timestamp(Utc::now()),
                    )
                    .await
                {
                    Err(EndpointStoreError::Validation(message))
                        if message == "endpoint version conflict" =>
                    {
                        return Ok(())
                    }
                    result => result?,
                }
            }
        }
        let mut state = snapshot.state.clone();
        state.cleanup.remove(0);
        self.write_slot(slot, Some(snapshot.revision), &state)
            .await?;
        Ok(())
    }

    /// Stage, publish and repair a device registration. Writers can help an interrupted predecessor.
    pub(super) async fn register_current_slot(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        request.validate().map_err(EndpointStoreError::Validation)?;
        let device_id = request.caller.device_id;
        if request
            .owner_snapshot
            .iter()
            .any(|owner| owner.device_id != device_id)
        {
            return Err(EndpointStoreError::Validation(
                "owner snapshot spans devices".into(),
            ));
        }
        self.init_schema().await?;
        let slot = SlotKey {
            tenant_id: request.key.tenant_id,
            app_id: request.key.app_id,
            device_id,
            token_type: request.key.token_type,
            app_sandbox: request.key.app_sandbox,
        };
        let mut submitted: Option<Candidate> = None;
        let mut registered = None;
        for attempt in 0..LWT_MAX_ATTEMPTS {
            let snapshot = self.device_slot(&slot).await?;
            if let Some(snapshot) = snapshot.as_ref() {
                if let Some(prior) = snapshot.state.cleanup.first() {
                    self.repair_slot_cleanup(&slot, snapshot, prior).await?;
                    continue;
                }
                if let Some(result) = registered.take() {
                    return Ok(result);
                }
                if let Some(pending) = &snapshot.state.pending {
                    let published = self.publish_slot(&slot, snapshot, pending).await;
                    let own_attempt = submitted
                        .as_ref()
                        .is_some_and(|candidate| candidate.same_attempt(pending));
                    match published {
                        Ok(result) if own_attempt => registered = result,
                        Err(error)
                            if own_attempt
                                || !matches!(error, EndpointStoreError::Validation(_)) =>
                        {
                            return Err(error)
                        }
                        _ => {}
                    }
                    continue;
                }
                // A different helper may already have published the immutable candidate.
                if let Some(candidate) = submitted.as_ref() {
                    let target = candidate.target();
                    if snapshot.state.current.as_ref() == Some(&target.key.token_hash)
                        && self.endpoint_after_recovery(&target.key).await?.as_ref() == Some(target)
                    {
                        return Ok(target.clone());
                    }
                }
            }
            let candidate = self.prepare_slot_candidate(&request).await?;
            if let Some(snapshot) = snapshot.as_ref() {
                if let Candidate::Existing(endpoint) = &candidate {
                    if snapshot.state.current.as_ref() == Some(&endpoint.key.token_hash) {
                        return Ok(endpoint.clone());
                    }
                }
            }
            let mut state = snapshot
                .as_ref()
                .map_or_else(SlotState::default, |snapshot| snapshot.state.clone());
            state.pending = Some(candidate.clone());
            let revision = snapshot.as_ref().map(|snapshot| snapshot.revision);
            if self.write_slot(&slot, revision, &state).await? != LwtOutcome::Rejected {
                submitted = Some(candidate);
            }
            lwt_backoff(attempt).await;
        }
        Err(EndpointStoreError::Query(
            "device-token slot publication is contended; retry".into(),
        ))
    }

    /// Resolve owner candidates using the authoritative slot rather than stale physical projections.
    pub(super) async fn visible_owner_endpoints(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
        lookup_keys: BTreeSet<DeviceTokenEndpointKey>,
    ) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
        for attempt in 0..LWT_MAX_ATTEMPTS {
            let slots = self
                .device_slots(scope.tenant_id, scope.app_id, scope.owner.device_id)
                .await?;
            let mut keys = lookup_keys.clone();
            for (&(token_type, app_sandbox), snapshot) in &slots {
                if let Some(hash) = &snapshot.state.current {
                    keys.insert(DeviceTokenEndpointKey {
                        tenant_id: scope.tenant_id,
                        app_id: scope.app_id,
                        token_type,
                        app_sandbox,
                        token_hash: hash.clone(),
                    });
                }
            }
            let mut endpoints = Vec::new();
            for key in keys {
                let state = slots
                    .get(&(key.token_type, key.app_sandbox))
                    .map(|snapshot| &snapshot.state);
                if state
                    .and_then(|state| state.current.as_ref())
                    .is_some_and(|current| current != &key.token_hash)
                {
                    continue;
                }
                let pending = state
                    .and_then(|state| state.pending.as_ref())
                    .filter(|candidate| candidate.target().key == key);
                let live = self
                    .endpoint_row(&key)
                    .await?
                    .map(endpoint_from_row)
                    .transpose()?;
                let endpoint = match pending {
                    Some(candidate) => live
                        .as_ref()
                        .and_then(|live| candidate.previous_for_owner(scope, live)),
                    None => live,
                };
                if let Some(endpoint) =
                    endpoint.filter(|endpoint| endpoint_matches_owner_scope(scope, endpoint))
                {
                    endpoints.push(endpoint);
                }
            }
            let latest = self
                .device_slots(scope.tenant_id, scope.app_id, scope.owner.device_id)
                .await?;
            if latest
                .iter()
                .map(|(key, slot)| (key, slot.revision))
                .eq(slots.iter().map(|(key, slot)| (key, slot.revision)))
            {
                return Ok(endpoints);
            }
            lwt_backoff(attempt).await;
        }
        Err(EndpointStoreError::Query(
            "device-token slot changed while resolving owner".into(),
        ))
    }
}
