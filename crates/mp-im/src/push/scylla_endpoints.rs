//! Native ScyllaDB persistence for the physical device-token endpoint aggregate.

use chrono::{DateTime, Utc};
use scylla::client::session::Session;
use scylla::errors::{DbError, ExecutionError, RequestAttemptError};
use scylla::value::{CqlValue, Row};
use scylla::{DeserializeRow, SerializeRow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::OnceCell;
use uuid::Uuid;

use super::endpoint_contract::{
    DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope,
    DeviceTokenEndpointOutboxEntity, DeviceTokenEndpointOutboxKind,
    DeviceTokenEndpointOutboxStatus, DeviceTokenEndpointOwnerScope, DeviceTokenKeyRetirementAudit,
    DeviceTokenKeyRetirementFreeze, DeviceTokenOwnerRelation, EndpointStoreError,
    ReencryptDeviceTokenEndpoint, RegisterDeviceTokenEndpoint,
};

mod device_slot;

impl From<ExecutionError> for EndpointStoreError {
    /// Preserves Scylla query failures at the endpoint storage boundary.
    fn from(error: ExecutionError) -> Self {
        Self::Query(error.to_string())
    }
}

impl From<serde_json::Error> for EndpointStoreError {
    /// Reports failures to encode or decode stored endpoint state.
    fn from(error: serde_json::Error) -> Self {
        Self::Serialization(error.to_string())
    }
}

const ENDPOINT_ROW_KIND: &str = "endpoint";
const OUTBOX_ROW_KIND: &str = "outbox";
const RETIREMENT_ROW_KIND: &str = "retirement";
const ENDPOINT_ROW_ID: Uuid = Uuid::nil();
const DUE_SHARD_COUNT: i8 = 16;
const MAX_OUTBOX_ERROR_LENGTH: usize = 1_024;
const TOKEN_MATERIAL_KIND: &str = "token";
const SECRET_MATERIAL_KIND: &str = "secret";
const INTENT_PREPARING: &str = "preparing";
const INTENT_READY: &str = "ready";
const INTENT_COMPLETED: &str = "completed";
const INTENT_CANCELLED: &str = "cancelled";
/// D-SCY-05: bounded attempts for one contended LWT step (reservation, release, intent phase, endpoint CAS).
const LWT_MAX_ATTEMPTS: usize = 48;
/// D-SCY-05: upper bound of one jittered back-off sleep between contended LWT attempts.
const LWT_MAX_BACKOFF_MS: u64 = 64;

/// Client-visible outcome of one lightweight transaction.
///
/// `Unknown` means the coordinator gave up (CAS write timeout under Paxos contention, client timeout,
/// broken connection, overload) and the proposal may or may not have been committed. Callers resolve it by
/// reading back the row keyed by their own request identifier (intent id), never by assuming failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LwtOutcome {
    Applied,
    Rejected,
    Unknown,
}

/// Classify a driver error of an LWT statement: true when the outcome is unknown (retry after read-back),
/// false when the statement certainly failed (propagate).
fn lwt_outcome_unknown(error: &ExecutionError) -> bool {
    match error {
        ExecutionError::RequestTimeout(_) => true,
        ExecutionError::LastAttemptError(RequestAttemptError::BrokenConnectionError(_)) => true,
        ExecutionError::LastAttemptError(RequestAttemptError::DbError(db_error, _)) => matches!(
            db_error,
            DbError::WriteTimeout { .. }
                | DbError::ReadTimeout { .. }
                | DbError::Unavailable { .. }
                | DbError::Overloaded
                | DbError::IsBootstrapping
                | DbError::RateLimitReached { .. }
        ),
        _ => false,
    }
}

/// Jittered exponential back-off for contended LWT retries (attempt 0 does not sleep).
async fn lwt_backoff(attempt: usize) {
    if attempt == 0 {
        return;
    }
    let ceiling = (2_u64 << attempt.min(5)).min(LWT_MAX_BACKOFF_MS);
    // Uuid v4 is already a CSPRNG-backed source; no extra dependency for jitter.
    let jitter = (Uuid::new_v4().as_u128() as u64) % (ceiling + 1);
    tokio::time::sleep(Duration::from_millis(jitter.max(1))).await;
}

fn scylla_timestamp(now: DateTime<Utc>) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp_millis(now.timestamp_millis())
        .expect("current timestamp must be representable at millisecond precision")
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct AggregateRow {
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    row_kind: String,
    row_id: Uuid,
    encrypted_token: Option<Vec<u8>>,
    token_key_version: Option<i64>,
    encrypted_secret: Option<Vec<u8>>,
    secret_key_version: Option<i64>,
    no_muted: Option<bool>,
    owner_snapshot: Option<String>,
    version: Option<i64>,
    created_at: Option<DateTime<Utc>>,
    updated_at: Option<DateTime<Utc>>,
    last_mutation_intent_id: Option<Uuid>,
    event_id: Option<Uuid>,
    event_kind: Option<String>,
    event_version: Option<i64>,
    event_created_at: Option<DateTime<Utc>>,
    status: Option<String>,
    retry_count: Option<i32>,
    next_attempt_at: Option<DateTime<Utc>>,
    lease_owner: Option<String>,
    lease_token: Option<Uuid>,
    lease_expires_at: Option<DateTime<Utc>>,
    last_error: Option<String>,
    delivered_at: Option<DateTime<Utc>>,
    due_shard: Option<i8>,
    due_at: Option<DateTime<Utc>>,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct OwnerLookupRow {
    tenant_id: Uuid,
    app_id: i64,
    user_id: i64,
    device_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct KeyVersionLookupRow {
    tenant_id: Uuid,
    app_id: i64,
    key_version: i64,
    material_kind: String,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct RetirementAuditRow {
    event_id: Uuid,
    tenant_id: Uuid,
    app_id: i64,
    key_version: i64,
    reference_count: i64,
    created_at: DateTime<Utc>,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct RetirementFreezeRow {
    tenant_id: Uuid,
    app_id: i64,
    key_version: i64,
    generation: i64,
    owner: String,
    started_at: DateTime<Utc>,
    active: bool,
    pending_mutation_ids: Option<BTreeSet<Uuid>>,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct MutationIntentRow {
    intent_id: Uuid,
    phase: String,
    payload: Vec<u8>,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct MutationIntentLocatorRow {
    intent_id: Uuid,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct EventLocatorRow {
    event_id: Uuid,
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    row_id: Uuid,
    due_shard: i8,
}

#[derive(DeserializeRow)]
#[scylla(crate = scylla)]
struct DueLocatorRow {
    due_shard: i8,
    due_at: DateTime<Utc>,
    event_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum EndpointMutationKind {
    Register,
    Reencrypt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EndpointMutationIntent {
    intent_id: Uuid,
    kind: EndpointMutationKind,
    previous: Option<DeviceTokenEndpoint>,
    target: DeviceTokenEndpoint,
}

enum ReadyIntentExecution {
    Completed(DeviceTokenEndpoint),
    Superseded(Uuid),
}

impl EndpointMutationIntent {
    fn scopes(&self) -> Vec<DeviceTokenEndpointKeyVersionScope> {
        mutation_target_scopes(
            &self.target.key,
            self.target.token_key_version,
            self.target.secret_key_version,
        )
    }

    fn outbox_kind(&self) -> DeviceTokenEndpointOutboxKind {
        match self.kind {
            EndpointMutationKind::Register if self.previous.is_some() => {
                DeviceTokenEndpointOutboxKind::OwnerSetReplaced
            }
            EndpointMutationKind::Register => DeviceTokenEndpointOutboxKind::Registered,
            EndpointMutationKind::Reencrypt => DeviceTokenEndpointOutboxKind::Reencrypted,
        }
    }

    fn validates(&self) -> Result<(), EndpointStoreError> {
        self.target
            .key
            .validate()
            .map_err(EndpointStoreError::Serialization)?;
        if self.intent_id.is_nil()
            || self.target.encrypted_token.is_empty()
            || self.target.token_key_version == 0
            || self
                .target
                .encrypted_secret
                .as_ref()
                .is_some_and(Vec::is_empty)
            || self.target.encrypted_secret.is_some() != self.target.secret_key_version.is_some()
            || self.target.secret_key_version == Some(0)
            || self.target.owner_snapshot.is_empty()
            || self.target.version == 0
        {
            return Err(EndpointStoreError::Serialization(
                "invalid device-token mutation intent payload".into(),
            ));
        }
        if let Some(previous) = &self.previous {
            if previous.key != self.target.key || previous.version >= self.target.version {
                return Err(EndpointStoreError::Serialization(
                    "invalid device-token mutation intent fence".into(),
                ));
            }
        }
        for owner in &self.target.owner_snapshot {
            owner
                .validate()
                .map_err(EndpointStoreError::Serialization)?;
        }
        Ok(())
    }

    fn target_matches(&self, endpoint: &DeviceTokenEndpoint) -> bool {
        endpoint.key == self.target.key
            && endpoint.encrypted_token == self.target.encrypted_token
            && endpoint.token_key_version == self.target.token_key_version
            && endpoint.encrypted_secret == self.target.encrypted_secret
            && endpoint.secret_key_version == self.target.secret_key_version
            && endpoint.no_muted == self.target.no_muted
            && endpoint.owner_snapshot == self.target.owner_snapshot
            && endpoint.version == self.target.version
    }

    fn can_apply_to(&self, current: Option<&DeviceTokenEndpoint>) -> bool {
        match (&self.previous, current) {
            (None, None) => true,
            (Some(previous), Some(current)) if current.key == previous.key => match self.kind {
                EndpointMutationKind::Register => current.version == previous.version,
                EndpointMutationKind::Reencrypt => {
                    current.version == previous.version
                        && current.token_key_version == previous.token_key_version
                        && current.secret_key_version == previous.secret_key_version
                }
            },
            _ => false,
        }
    }
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct CreateValues {
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    endpoint_row_kind: String,
    endpoint_row_id: Uuid,
    encrypted_token: Vec<u8>,
    token_key_version: i64,
    encrypted_secret: Option<Vec<u8>>,
    secret_key_version: Option<i64>,
    no_muted: bool,
    owner_snapshot: String,
    version: i64,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    last_mutation_intent_id: Uuid,
    outbox_tenant_id: Uuid,
    outbox_app_id: i64,
    outbox_token_type: i32,
    outbox_app_sandbox: bool,
    outbox_token_hash: String,
    outbox_row_kind: String,
    outbox_row_id: Uuid,
    event_id: Uuid,
    event_kind: String,
    event_version: i64,
    event_created_at: DateTime<Utc>,
    outbox_status: String,
    outbox_retry_count: i32,
    outbox_next_attempt_at: DateTime<Utc>,
    outbox_due_shard: i8,
    outbox_due_at: DateTime<Utc>,
    retirement_version: i64,
    retirement_tenant_id: Uuid,
    retirement_app_id: i64,
    retirement_token_type: i32,
    retirement_app_sandbox: bool,
    retirement_token_hash: String,
    retirement_row_kind: String,
    retirement_row_id: Uuid,
    expected_retirement_version: i64,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct UpdateValues {
    encrypted_token: Vec<u8>,
    token_key_version: i64,
    encrypted_secret: Option<Vec<u8>>,
    secret_key_version: Option<i64>,
    no_muted: bool,
    owner_snapshot: String,
    version: i64,
    updated_at: DateTime<Utc>,
    last_mutation_intent_id: Uuid,
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    endpoint_row_kind: String,
    endpoint_row_id: Uuid,
    expected_version: i64,
    outbox_tenant_id: Uuid,
    outbox_app_id: i64,
    outbox_token_type: i32,
    outbox_app_sandbox: bool,
    outbox_token_hash: String,
    outbox_row_kind: String,
    outbox_row_id: Uuid,
    event_id: Uuid,
    event_kind: String,
    event_version: i64,
    event_created_at: DateTime<Utc>,
    outbox_status: String,
    outbox_retry_count: i32,
    outbox_next_attempt_at: DateTime<Utc>,
    outbox_due_shard: i8,
    outbox_due_at: DateTime<Utc>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct ReencryptValues {
    encrypted_token: Vec<u8>,
    token_key_version: i64,
    encrypted_secret: Option<Vec<u8>>,
    secret_key_version: Option<i64>,
    version: i64,
    updated_at: DateTime<Utc>,
    last_mutation_intent_id: Uuid,
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    endpoint_row_kind: String,
    endpoint_row_id: Uuid,
    expected_version: i64,
    outbox_tenant_id: Uuid,
    outbox_app_id: i64,
    outbox_token_type: i32,
    outbox_app_sandbox: bool,
    outbox_token_hash: String,
    outbox_row_kind: String,
    outbox_row_id: Uuid,
    event_id: Uuid,
    event_kind: String,
    event_version: i64,
    event_created_at: DateTime<Utc>,
    outbox_status: String,
    outbox_retry_count: i32,
    outbox_next_attempt_at: DateTime<Utc>,
    outbox_due_shard: i8,
    outbox_due_at: DateTime<Utc>,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct DeleteValues {
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    endpoint_row_kind: String,
    endpoint_row_id: Uuid,
    expected_version: i64,
    outbox_tenant_id: Uuid,
    outbox_app_id: i64,
    outbox_token_type: i32,
    outbox_app_sandbox: bool,
    outbox_token_hash: String,
    outbox_row_kind: String,
    outbox_row_id: Uuid,
    event_id: Uuid,
    event_kind: String,
    event_version: i64,
    event_created_at: DateTime<Utc>,
    outbox_status: String,
    outbox_retry_count: i32,
    outbox_next_attempt_at: DateTime<Utc>,
    outbox_due_shard: i8,
    outbox_due_at: DateTime<Utc>,
    retired_token_key_version: i64,
    retired_secret_key_version: Option<i64>,
    retirement_tenant_id: Uuid,
    retirement_app_id: i64,
    retirement_token_type: i32,
    retirement_app_sandbox: bool,
    retirement_token_hash: String,
    retirement_row_kind: String,
    retirement_row_id: Uuid,
    retirement_version: i64,
}

#[derive(SerializeRow)]
#[scylla(crate = scylla, flavor = "enforce_order", skip_name_checks)]
struct RemoveOwnerValues {
    owner_snapshot: String,
    version: i64,
    updated_at: DateTime<Utc>,
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    endpoint_row_kind: String,
    endpoint_row_id: Uuid,
    expected_version: i64,
    outbox_tenant_id: Uuid,
    outbox_app_id: i64,
    outbox_token_type: i32,
    outbox_app_sandbox: bool,
    outbox_token_hash: String,
    outbox_row_kind: String,
    outbox_row_id: Uuid,
    event_id: Uuid,
    event_kind: String,
    event_version: i64,
    event_created_at: DateTime<Utc>,
    outbox_status: String,
    outbox_retry_count: i32,
    outbox_next_attempt_at: DateTime<Utc>,
    outbox_due_shard: i8,
    outbox_due_at: DateTime<Utc>,
}

/// Key fields needed to conditionally transition one physical outbox row.
struct OutboxSource {
    tenant_id: Uuid,
    app_id: i64,
    token_type: i32,
    app_sandbox: bool,
    token_hash: String,
    row_id: Uuid,
    due_at: DateTime<Utc>,
}

/// ScyllaDB-backed physical endpoint aggregate.
pub struct ScyllaDeviceTokenEndpoints {
    session: Arc<Session>,
    schema_ready: OnceCell<()>,
}

impl ScyllaDeviceTokenEndpoints {
    /// Construct a repository backed by a ScyllaDB session.
    pub fn new(session: Arc<Session>) -> Self {
        Self {
            session,
            schema_ready: OnceCell::new(),
        }
    }

    /// Cache successful initialization for the lifetime of this repository.
    async fn init_schema(&self) -> Result<(), EndpointStoreError> {
        self.schema_ready
            .get_or_try_init(|| self.install_schema())
            .await?;
        Ok(())
    }

    /// Install the endpoint schema and its projections before accepting requests.
    async fn install_schema(&self) -> Result<(), EndpointStoreError> {
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_aggregate (\
                tenant_id uuid, app_id bigint, token_type int, app_sandbox boolean, token_hash text,\
                 row_kind text, row_id uuid, encrypted_token blob, token_key_version bigint, encrypted_secret blob, secret_key_version bigint, no_muted boolean,\
                 owner_snapshot text, version bigint, created_at timestamp, updated_at timestamp, last_mutation_intent_id uuid,\
                 event_id uuid, event_kind text, event_version bigint, event_created_at timestamp,\
                 status text, retry_count int, next_attempt_at timestamp, lease_owner text,\
                 lease_token uuid, lease_expires_at timestamp, last_error text, delivered_at timestamp,\
                 due_shard tinyint, due_at timestamp,\
                 PRIMARY KEY ((tenant_id, app_id, token_type, app_sandbox, token_hash), row_kind, row_id)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_owner_lookup (\
                 tenant_id uuid, app_id bigint, user_id bigint, device_id bigint,\
                 token_type int, app_sandbox boolean, token_hash text,\
                 PRIMARY KEY ((tenant_id, app_id, user_id, device_id), token_type, app_sandbox, token_hash)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_key_version_lookup (\
                 tenant_id uuid, app_id bigint, key_version bigint, material_kind text,\
                 token_type int, app_sandbox boolean, token_hash text, endpoint_version bigint,\
                 PRIMARY KEY ((tenant_id, app_id, key_version), material_kind, token_type, app_sandbox, token_hash)\
                )",
                &[],
            )
            .await?;
        self.ensure_key_reference_version_column().await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox_by_event (\
                 event_id uuid PRIMARY KEY, tenant_id uuid, app_id bigint, token_type int,\
                 app_sandbox boolean, token_hash text, row_id uuid, due_shard tinyint\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_outbox_due (\
                 due_shard tinyint, due_at timestamp, event_id uuid,\
                 PRIMARY KEY ((due_shard), due_at, event_id)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_key_retirement_audit (\
                 tenant_id uuid, app_id bigint, key_version bigint, created_at timestamp, event_id uuid,\
                 reference_count bigint,\
                 PRIMARY KEY ((tenant_id, app_id, key_version), created_at, event_id)\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_key_retirement_freeze (\
                 tenant_id uuid, app_id bigint, key_version bigint, generation bigint, owner text,\
                 started_at timestamp, active boolean, pending_mutation_ids set<uuid>,\
                 PRIMARY KEY ((tenant_id, app_id, key_version))\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_mutation_intent (\
                 intent_id uuid PRIMARY KEY, phase text, payload blob\
                )",
                &[],
            )
            .await?;
        self.session
            .query_unpaged(
                "CREATE TABLE IF NOT EXISTS device_token_endpoint_mutation_intent_by_scope (\
                 tenant_id uuid, app_id bigint, key_version bigint, intent_id uuid,\
                 PRIMARY KEY ((tenant_id, app_id, key_version), intent_id)\
                )",
                &[],
            )
            .await?;
        self.init_device_slot_schema().await
    }

    async fn retirement_freeze_record(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Option<RetirementFreezeRow>, EndpointStoreError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, key_version, generation, owner, started_at, active, pending_mutation_ids \
                 FROM device_token_key_retirement_freeze \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ?",
                (scope.tenant_id, scope.app_id, i64::from(scope.key_version)),
            )
            .await?;
        let row = result
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<RetirementFreezeRow>()
            .map_err(query)?;
        let Some(row) = row else {
            return Ok(None);
        };
        if row.tenant_id != scope.tenant_id
            || row.app_id != scope.app_id
            || row.key_version != i64::from(scope.key_version)
        {
            return Err(EndpointStoreError::Serialization(
                "retirement freeze returned an endpoint outside its requested scope".into(),
            ));
        }
        if row.generation < 0 || (row.active && row.generation == 0) {
            return Err(EndpointStoreError::Serialization(
                "invalid device-token freeze generation".into(),
            ));
        }
        Ok(Some(row))
    }

    async fn retirement_freeze(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Option<DeviceTokenKeyRetirementFreeze>, EndpointStoreError> {
        let Some(row) = self.retirement_freeze_record(scope).await? else {
            return Ok(None);
        };
        if !row.active {
            return Ok(None);
        }
        if row
            .pending_mutation_ids
            .as_ref()
            .is_some_and(|pending| !pending.is_empty())
        {
            return Err(EndpointStoreError::Serialization(
                "active device-token freeze has pending writer intents".into(),
            ));
        }
        let freeze = DeviceTokenKeyRetirementFreeze {
            scope: *scope,
            generation: u64::try_from(row.generation).map_err(|_| {
                EndpointStoreError::Serialization("invalid device-token freeze generation".into())
            })?,
            owner: row.owner,
            started_at: row.started_at,
        };
        freeze
            .validate()
            .map_err(EndpointStoreError::Serialization)?;
        Ok(Some(freeze))
    }

    async fn load_mutation_intent(
        &self,
        intent_id: Uuid,
    ) -> Result<(String, EndpointMutationIntent), EndpointStoreError> {
        let row = self
            .session
            .query_unpaged(
                "SELECT intent_id, phase, payload FROM device_token_endpoint_mutation_intent WHERE intent_id = ?",
                (intent_id,),
            )
            .await?
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<MutationIntentRow>()
            .map_err(query)?
            .ok_or_else(|| EndpointStoreError::Query("device-token mutation intent is missing".into()))?;
        if row.intent_id != intent_id {
            return Err(EndpointStoreError::Serialization(
                "device-token mutation intent returned a different identifier".into(),
            ));
        }
        let intent =
            bincode::deserialize::<EndpointMutationIntent>(&row.payload).map_err(|error| {
                EndpointStoreError::Serialization(format!(
                    "invalid device-token mutation intent payload: {error}"
                ))
            })?;
        if intent.intent_id != intent_id {
            return Err(EndpointStoreError::Serialization(
                "device-token mutation intent payload identifier mismatch".into(),
            ));
        }
        intent.validates()?;
        Ok((row.phase, intent))
    }

    async fn persist_mutation_intent(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<(), EndpointStoreError> {
        intent.validates()?;
        let payload = bincode::serialize(intent).map_err(|error| {
            EndpointStoreError::Serialization(format!(
                "encode device-token mutation intent: {error}"
            ))
        })?;
        for attempt in 0..LWT_MAX_ATTEMPTS {
            lwt_backoff(attempt).await;
            match self
                .try_lwt(
                    "INSERT INTO device_token_endpoint_mutation_intent (intent_id, phase, payload) VALUES (?, ?, ?) IF NOT EXISTS",
                    (intent.intent_id, INTENT_PREPARING, payload.clone()),
                )
                .await?
            {
                LwtOutcome::Applied => return Ok(()),
                // A retry or another slot helper can already have persisted this exact intent.
                LwtOutcome::Rejected | LwtOutcome::Unknown => {
                    if let Some(stored) = self.mutation_intent_payload(intent.intent_id).await? {
                        if stored == payload {
                            return Ok(());
                        }
                        return Err(EndpointStoreError::Internal(
                            "device-token mutation intent identifier collision".into(),
                        ));
                    }
                }
            }
        }
        Err(EndpointStoreError::Query(
            "device-token mutation intent persist outcome stayed unknown".into(),
        ))
    }

    /// Raw payload of one mutation intent (read-back after an unknown LWT outcome).
    async fn mutation_intent_payload(
        &self,
        intent_id: Uuid,
    ) -> Result<Option<Vec<u8>>, EndpointStoreError> {
        Ok(self
            .session
            .query_unpaged(
                "SELECT intent_id, phase, payload FROM device_token_endpoint_mutation_intent WHERE intent_id = ?",
                (intent_id,),
            )
            .await?
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<MutationIntentRow>()
            .map_err(query)?
            .map(|row| row.payload))
    }

    async fn transition_mutation_intent(
        &self,
        intent_id: Uuid,
        expected_phase: &str,
        next_phase: &str,
    ) -> Result<bool, EndpointStoreError> {
        for attempt in 0..LWT_MAX_ATTEMPTS {
            lwt_backoff(attempt).await;
            match self
                .try_lwt(
                    "UPDATE device_token_endpoint_mutation_intent SET phase = ? WHERE intent_id = ? IF phase = ?",
                    (next_phase, intent_id, expected_phase),
                )
                .await?
            {
                LwtOutcome::Applied => return Ok(true),
                LwtOutcome::Rejected if attempt == 0 => return Ok(false),
                LwtOutcome::Rejected | LwtOutcome::Unknown => {
                    // Read back by intent id: our own earlier proposal may have committed.
                    let (phase, _) = self.load_mutation_intent(intent_id).await?;
                    if phase == next_phase {
                        return Ok(true);
                    }
                    if phase != expected_phase {
                        return Ok(false);
                    }
                }
            }
        }
        Err(EndpointStoreError::Query(
            "device-token mutation intent phase transition outcome stayed unknown".into(),
        ))
    }

    async fn write_intent_locator(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        intent_id: Uuid,
    ) -> Result<(), EndpointStoreError> {
        self.session
            .query_unpaged(
                "INSERT INTO device_token_endpoint_mutation_intent_by_scope \
                 (tenant_id, app_id, key_version, intent_id) VALUES (?, ?, ?, ?)",
                (
                    scope.tenant_id,
                    scope.app_id,
                    i64::from(scope.key_version),
                    intent_id,
                ),
            )
            .await?;
        Ok(())
    }

    async fn intent_ids_for_scope(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<Uuid>, EndpointStoreError> {
        let rows = self
            .session
            .query_unpaged(
                "SELECT intent_id FROM device_token_endpoint_mutation_intent_by_scope \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ?",
                (scope.tenant_id, scope.app_id, i64::from(scope.key_version)),
            )
            .await?
            .into_rows_result()
            .map_err(query)?
            .rows::<MutationIntentLocatorRow>()
            .map_err(query)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(query)?;
        Ok(rows.into_iter().map(|row| row.intent_id).collect())
    }

    async fn reserve_mutation_scope(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        intent_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), EndpointStoreError> {
        let now = scylla_timestamp(now);
        // D-SCY-05: every attempt re-reads the scope row, so an unknown outcome of an earlier attempt is
        // resolved by checking whether our intent id is already a member.
        for attempt in 0..LWT_MAX_ATTEMPTS {
            lwt_backoff(attempt).await;
            let Some(row) = self.retirement_freeze_record(scope).await? else {
                let _ = self
                    .try_lwt(
                        "INSERT INTO device_token_key_retirement_freeze \
                         (tenant_id, app_id, key_version, generation, owner, started_at, active, pending_mutation_ids) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                        (
                            scope.tenant_id,
                            scope.app_id,
                            i64::from(scope.key_version),
                            0_i64,
                            "",
                            now,
                            false,
                            BTreeSet::from([intent_id]),
                        ),
                    )
                    .await?;
                continue;
            };
            if row.active {
                return Err(EndpointStoreError::Validation(
                    "device-token key version is frozen for new writers".into(),
                ));
            }
            let mut pending = row.pending_mutation_ids.clone().unwrap_or_default();
            if !pending.insert(intent_id) {
                return Ok(());
            }
            if self
                .try_lwt(
                    "UPDATE device_token_key_retirement_freeze SET pending_mutation_ids = ? \
                     WHERE tenant_id = ? AND app_id = ? AND key_version = ? \
                     IF active = false AND generation = ? AND pending_mutation_ids = ?",
                    (
                        pending,
                        scope.tenant_id,
                        scope.app_id,
                        i64::from(scope.key_version),
                        row.generation,
                        row.pending_mutation_ids,
                    ),
                )
                .await?
                == LwtOutcome::Applied
            {
                return Ok(());
            }
        }
        Err(EndpointStoreError::Validation(
            "device-token mutation reservation conflict".into(),
        ))
    }

    async fn release_mutation_scope(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        intent_id: Uuid,
    ) -> Result<(), EndpointStoreError> {
        for attempt in 0..LWT_MAX_ATTEMPTS {
            lwt_backoff(attempt).await;
            let Some(row) = self.retirement_freeze_record(scope).await? else {
                return Ok(());
            };
            // D-SCY-04: an intent that never reserved this scope (e.g. its reservation was rejected because
            // the scope is frozen) has nothing to release, so it must not turn the original rejection into a
            // release error. Only a reserved intent under an active freeze is an invariant violation.
            let Some(mut pending) = row.pending_mutation_ids.clone() else {
                return Ok(());
            };
            if !pending.remove(&intent_id) {
                return Ok(());
            }
            if row.active {
                return Err(EndpointStoreError::Serialization(
                    "cannot release a writer intent from an active device-token freeze".into(),
                ));
            }
            // Unknown outcome: the next attempt re-reads and returns once our id is gone.
            if self
                .try_lwt(
                    "UPDATE device_token_key_retirement_freeze SET pending_mutation_ids = ? \
                     WHERE tenant_id = ? AND app_id = ? AND key_version = ? \
                     IF active = false AND generation = ? AND pending_mutation_ids = ?",
                    (
                        pending,
                        scope.tenant_id,
                        scope.app_id,
                        i64::from(scope.key_version),
                        row.generation,
                        row.pending_mutation_ids,
                    ),
                )
                .await?
                == LwtOutcome::Applied
            {
                return Ok(());
            }
        }
        Err(EndpointStoreError::Query(
            "device-token mutation reservation release conflict".into(),
        ))
    }

    async fn delete_intent_locator(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        intent_id: Uuid,
    ) -> Result<(), EndpointStoreError> {
        self.session
            .query_unpaged(
                "DELETE FROM device_token_endpoint_mutation_intent_by_scope \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND intent_id = ?",
                (
                    scope.tenant_id,
                    scope.app_id,
                    i64::from(scope.key_version),
                    intent_id,
                ),
            )
            .await?;
        Ok(())
    }

    async fn release_intent_reservations(
        &self,
        intent: &EndpointMutationIntent,
        delete_locators: bool,
    ) -> Result<(), EndpointStoreError> {
        for scope in intent.scopes() {
            self.release_mutation_scope(&scope, intent.intent_id)
                .await?;
            if delete_locators {
                self.delete_intent_locator(&scope, intent.intent_id).await?;
            }
        }
        Ok(())
    }

    async fn cancel_preparing_intent(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<(), EndpointStoreError> {
        if !self
            .transition_mutation_intent(intent.intent_id, INTENT_PREPARING, INTENT_CANCELLED)
            .await?
        {
            let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
            if phase != INTENT_CANCELLED {
                return Err(EndpointStoreError::Query(
                    "device-token mutation intent changed while preparing".into(),
                ));
            }
        }
        // A stale preparer can still reserve after cancellation; retain locators so a later
        // freeze attempt can find and remove that UUID without relying on a lease.
        self.release_intent_reservations(intent, false).await
    }

    async fn begin_mutation_intent(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<(), EndpointStoreError> {
        self.persist_mutation_intent(intent).await?;
        let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
        match phase.as_str() {
            INTENT_READY | INTENT_COMPLETED => return Ok(()),
            INTENT_PREPARING => {}
            _ => return Err(Self::cancelled_registration()),
        }
        for scope in intent.scopes() {
            self.write_intent_locator(&scope, intent.intent_id).await?;
        }
        for scope in intent.scopes() {
            if let Err(error) = self
                .reserve_mutation_scope(&scope, intent.intent_id, intent.target.updated_at)
                .await
            {
                if self.finish_preparing_intent(intent, false).await? {
                    return Ok(());
                }
                return Err(error);
            }
        }
        if self.finish_preparing_intent(intent, true).await? {
            Ok(())
        } else {
            Err(Self::cancelled_registration())
        }
    }

    /// Advance or cancel preparation and reconcile a concurrent helper's outcome.
    async fn finish_preparing_intent(
        &self,
        intent: &EndpointMutationIntent,
        ready: bool,
    ) -> Result<bool, EndpointStoreError> {
        let next = if ready {
            INTENT_READY
        } else {
            INTENT_CANCELLED
        };
        self.transition_mutation_intent(intent.intent_id, INTENT_PREPARING, next)
            .await?;
        let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
        match phase.as_str() {
            INTENT_READY => Ok(true),
            INTENT_COMPLETED => {
                self.release_intent_reservations(intent, true).await?;
                Ok(true)
            }
            INTENT_CANCELLED => {
                self.release_intent_reservations(intent, false).await?;
                Ok(false)
            }
            _ => Err(EndpointStoreError::Query(
                "device-token intent preparation is unresolved".into(),
            )),
        }
    }

    /// Preserve the registration conflict used by legacy unconditional retries.
    fn cancelled_registration() -> EndpointStoreError {
        EndpointStoreError::Validation(
            "device-token mutation intent was cancelled before endpoint mutation".into(),
        )
    }

    async fn recover_scope_intents(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<(), EndpointStoreError> {
        for intent_id in self.intent_ids_for_scope(scope).await? {
            self.recover_mutation_intent(intent_id).await?;
        }
        Ok(())
    }

    async fn endpoint_row(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<AggregateRow>, EndpointStoreError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id,\
                 encrypted_token, token_key_version, encrypted_secret, secret_key_version, no_muted, owner_snapshot, version, created_at, updated_at, last_mutation_intent_id,\
                 event_id, event_kind, event_version, event_created_at, status, retry_count,\
                 next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, delivered_at, due_shard, due_at \
                 FROM device_token_endpoint_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? \
                 AND row_kind = ? AND row_id = ?",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    ENDPOINT_ROW_KIND,
                    ENDPOINT_ROW_ID,
                ),
            )
            .await?;
        result
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<AggregateRow>()
            .map_err(query)
    }

    /// Gets the last retirement version used to fence creation of this physical key.
    async fn retirement_version(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<u64>, EndpointStoreError> {
        let rows = self
            .session
            .query_unpaged(
                "SELECT version FROM device_token_endpoint_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? \
                 AND token_hash = ? AND row_kind = ? AND row_id = ?",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    RETIREMENT_ROW_KIND,
                    ENDPOINT_ROW_ID,
                ),
            )
            .await?
            .into_rows_result()
            .map_err(query)?;
        rows.maybe_first_row::<(i64,)>()
            .map_err(query)?
            .map(|(version,)| {
                u64::try_from(version).map_err(|_| {
                    EndpointStoreError::Serialization("invalid endpoint retirement version".into())
                })
            })
            .transpose()
    }

    /// Initializes the fence from durable outbox history for endpoints removed by older binaries.
    async fn ensure_retirement_version(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<u64, EndpointStoreError> {
        if let Some(version) = self.retirement_version(key).await? {
            return Ok(version);
        }
        let rows = self
            .session
            .query_unpaged(
                "SELECT max(event_version) FROM device_token_endpoint_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? \
                 AND token_hash = ? AND row_kind = ?",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    OUTBOX_ROW_KIND,
                ),
            )
            .await?
            .into_rows_result()
            .map_err(query)?;
        let (version,) = rows.single_row::<(Option<i64>,)>().map_err(query)?;
        let version = version.unwrap_or(0);
        let initial = u64::try_from(version).map_err(|_| {
            EndpointStoreError::Serialization("invalid endpoint outbox version".into())
        })?;
        let outcome = self
            .try_lwt(
                "INSERT INTO device_token_endpoint_aggregate \
             (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, version) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    RETIREMENT_ROW_KIND,
                    ENDPOINT_ROW_ID,
                    version,
                ),
            )
            .await?;
        if outcome == LwtOutcome::Applied {
            return Ok(initial);
        }
        self.retirement_version(key).await?.ok_or_else(|| {
            EndpointStoreError::Query("Scylla endpoint retirement fence was not persisted".into())
        })
    }

    /// Run one LWT and report Applied / Rejected / Unknown (D-SCY-05). Only errors with a certain outcome
    /// are returned as `Err`; an unknown outcome must be resolved by the caller through a read-back.
    async fn try_lwt(
        &self,
        query_text: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<LwtOutcome, EndpointStoreError> {
        let result = match self.session.query_unpaged(query_text, values).await {
            Ok(result) => result,
            Err(error) if lwt_outcome_unknown(&error) => {
                tracing::debug!(error = %error, "device-token endpoint LWT outcome unknown; caller reads back");
                return Ok(LwtOutcome::Unknown);
            }
            Err(error) => return Err(error.into()),
        };
        let row = result
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<Row>()
            .map_err(query)?
            .ok_or_else(|| EndpointStoreError::Query("Scylla LWT returned no row".into()))?;
        match row.columns.first() {
            Some(Some(CqlValue::Boolean(true))) => Ok(LwtOutcome::Applied),
            Some(Some(CqlValue::Boolean(false))) => Ok(LwtOutcome::Rejected),
            _ => Err(EndpointStoreError::Query(
                "Scylla LWT result did not contain [applied]".into(),
            )),
        }
    }

    /// Run one LWT whose caller has no read-back path: an unknown outcome is an error.
    async fn apply_lwt(
        &self,
        query_text: &str,
        values: impl scylla::serialize::row::SerializeRow,
    ) -> Result<bool, EndpointStoreError> {
        match self.try_lwt(query_text, values).await? {
            LwtOutcome::Applied => Ok(true),
            LwtOutcome::Rejected => Ok(false),
            LwtOutcome::Unknown => Err(EndpointStoreError::Query(
                "Scylla LWT outcome unknown (coordinator timeout)".into(),
            )),
        }
    }

    /// Decode all rows returned by one endpoint aggregate query.
    async fn rows(
        &self,
        result: scylla::response::query_result::QueryResult,
    ) -> Result<Vec<AggregateRow>, EndpointStoreError> {
        result
            .into_rows_result()
            .map_err(query)?
            .rows::<AggregateRow>()
            .map_err(query)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(query)
    }

    /// Locate an endpoint outbox event through its immutable event locator.
    async fn outbox_row(&self, event_id: Uuid) -> Result<Option<AggregateRow>, EndpointStoreError> {
        let result = self
            .session
            .query_unpaged(
                "SELECT event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, row_id, due_shard \
                 FROM device_token_endpoint_outbox_by_event WHERE event_id = ?",
                (event_id,),
            )
            .await?;
        let locator = result
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<EventLocatorRow>()
            .map_err(query)?;
        let Some(locator) = locator else {
            return Ok(None);
        };
        if locator.event_id != event_id || locator.row_id == ENDPOINT_ROW_ID {
            return Err(EndpointStoreError::Serialization(
                "invalid endpoint event locator".into(),
            ));
        }
        let aggregate = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id,\
                 encrypted_token, token_key_version, encrypted_secret, secret_key_version, no_muted, owner_snapshot, version, created_at, updated_at, last_mutation_intent_id,\
                 event_id, event_kind, event_version, event_created_at, status, retry_count,\
                 next_attempt_at, lease_owner, lease_token, lease_expires_at, last_error, delivered_at, due_shard, due_at \
                 FROM device_token_endpoint_aggregate WHERE tenant_id = ? AND app_id = ? AND token_type = ? \
                 AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ?",
                (
                    locator.tenant_id,
                    locator.app_id,
                    locator.token_type,
                    locator.app_sandbox,
                    locator.token_hash.as_str(),
                    OUTBOX_ROW_KIND,
                    locator.row_id,
                ),
            )
            .await?;
        self.rows(aggregate).await?.into_iter().next().map_or_else(
            || Ok(None),
            |row| {
                if row.event_id == Some(event_id) && row.due_shard == Some(locator.due_shard) {
                    Ok(Some(row))
                } else {
                    Err(EndpointStoreError::Serialization(
                        "endpoint event locator does not match aggregate".into(),
                    ))
                }
            },
        )
    }

    async fn write_outbox_locators(
        &self,
        key: &DeviceTokenEndpointKey,
        event_id: Uuid,
        due_at: DateTime<Utc>,
    ) -> Result<(), EndpointStoreError> {
        let due_at = scylla_timestamp(due_at);
        let due_shard = Self::due_shard(event_id);
        self.session
            .query_unpaged(
                "INSERT INTO device_token_endpoint_outbox_by_event \
                 (event_id, tenant_id, app_id, token_type, app_sandbox, token_hash, row_id, due_shard) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                (
                    event_id,
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    event_id,
                    due_shard,
                ),
            )
            .await?;
        self.session
            .query_unpaged(
                "INSERT INTO device_token_endpoint_outbox_due (due_shard, due_at, event_id) VALUES (?, ?, ?)",
                (due_shard, due_at, event_id),
            )
            .await?;
        Ok(())
    }

    async fn move_due_locator(
        &self,
        event_id: Uuid,
        old_due_at: DateTime<Utc>,
        new_due_at: Option<DateTime<Utc>>,
    ) -> Result<(), EndpointStoreError> {
        let due_shard = Self::due_shard(event_id);
        let old_due_at = scylla_timestamp(old_due_at);
        let new_due_at = new_due_at.map(scylla_timestamp);
        if new_due_at == Some(old_due_at) {
            return Ok(());
        }
        if let Some(new_due_at) = new_due_at {
            self.session
                .query_unpaged(
                    "INSERT INTO device_token_endpoint_outbox_due (due_shard, due_at, event_id) VALUES (?, ?, ?)",
                    (due_shard, new_due_at, event_id),
                )
                .await?;
        }
        self.session
            .query_unpaged(
                "DELETE FROM device_token_endpoint_outbox_due WHERE due_shard = ? AND due_at = ? AND event_id = ?",
                (due_shard, old_due_at, event_id),
            )
            .await?;
        Ok(())
    }

    /// Assign a stable locator shard for the lifetime of an outbox event.
    fn due_shard(event_id: Uuid) -> i8 {
        (event_id.as_bytes()[0] & (DUE_SHARD_COUNT as u8 - 1)) as i8
    }

    /// Bound persisted delivery diagnostics without retaining unbounded provider text.
    fn bounded_error(error: &str) -> String {
        error.chars().take(MAX_OUTBOX_ERROR_LENGTH).collect()
    }

    /// Parse and validate a worker lease capability before a terminal transition.
    fn lease_token(lease_owner: &str, lease_token: &str) -> Result<Uuid, EndpointStoreError> {
        if lease_owner.trim().is_empty() {
            return Err(EndpointStoreError::Validation(
                "device-token endpoint outbox lease owner is required".into(),
            ));
        }
        lease_token
            .parse::<Uuid>()
            .map_err(|error| EndpointStoreError::Validation(error.to_string()))
    }

    async fn replace_owner_lookups(
        &self,
        key: &DeviceTokenEndpointKey,
        previous: &BTreeSet<DeviceTokenOwnerRelation>,
        current: &BTreeSet<DeviceTokenOwnerRelation>,
    ) -> Result<(), EndpointStoreError> {
        for owner in previous {
            if !current.contains(owner) {
                self.session
                    .query_unpaged(
                        "DELETE FROM device_token_endpoint_owner_lookup \
                         WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ? \
                         AND token_type = ? AND app_sandbox = ? AND token_hash = ?",
                        (
                            key.tenant_id,
                            key.app_id,
                            owner.user_id,
                            owner.device_id,
                            key.token_type,
                            key.app_sandbox,
                            key.token_hash.as_str(),
                        ),
                    )
                    .await?;
            }
        }
        for owner in current {
            self.session
                .query_unpaged(
                    "INSERT INTO device_token_endpoint_owner_lookup \
                     (tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash) \
                     VALUES (?, ?, ?, ?, ?, ?, ?)",
                    (
                        key.tenant_id,
                        key.app_id,
                        owner.user_id,
                        owner.device_id,
                        key.token_type,
                        key.app_sandbox,
                        key.token_hash.as_str(),
                    ),
                )
                .await?;
        }
        Ok(())
    }

    /// Upgrade a repository-managed legacy keyspace before writing versioned references.
    async fn ensure_key_reference_version_column(&self) -> Result<(), EndpointStoreError> {
        let keyspace = self.session.get_keyspace().ok_or_else(|| {
            EndpointStoreError::Configuration(
                "Scylla device-token schema requires a keyspace".into(),
            )
        })?;
        if self
            .has_key_reference_version_column(keyspace.as_str())
            .await?
        {
            return Ok(());
        }
        let migration = include_str!(
            "../../scylla/migrations/2026-11-27-000037_fence_device_token_key_references/up.scylla.cql"
        );
        if let Err(error) = self.session.query_unpaged(migration, &[]).await {
            // Another repository may have applied the same additive upgrade.
            if !self
                .has_key_reference_version_column(keyspace.as_str())
                .await?
            {
                return Err(error.into());
            }
        }
        Ok(())
    }

    /// Check the additive column without requiring Scylla 5.4 to support ALTER IF NOT EXISTS.
    async fn has_key_reference_version_column(
        &self,
        keyspace: &str,
    ) -> Result<bool, EndpointStoreError> {
        Ok(self
            .session
            .query_unpaged(
                "SELECT column_name FROM system_schema.columns \
             WHERE keyspace_name = ? AND table_name = ? AND column_name = ?",
                (
                    keyspace,
                    "device_token_endpoint_key_version_lookup",
                    "endpoint_version",
                ),
            )
            .await?
            .into_rows_result()
            .map_err(query)?
            .maybe_first_row::<(String,)>()
            .map_err(query)?
            .is_some())
    }

    /// Project a live material reference or remove references through the given endpoint version.
    async fn project_key_version(
        &self,
        key: &DeviceTokenEndpointKey,
        key_version: u32,
        material_kind: &str,
        endpoint_version: u64,
        live: bool,
    ) -> Result<(), EndpointStoreError> {
        let version = i64::try_from(endpoint_version)
            .map_err(|_| EndpointStoreError::Serialization("endpoint version overflow".into()))?;
        let values = (
            key.tenant_id,
            key.app_id,
            i64::from(key_version),
            material_kind,
            key.token_type,
            key.app_sandbox,
            key.token_hash.as_str(),
        );
        for attempt in 0..LWT_MAX_ATTEMPTS {
            lwt_backoff(attempt).await;
            let current = self
                .session
                .query_unpaged(
                    "SELECT endpoint_version FROM device_token_endpoint_key_version_lookup \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND material_kind = ? \
                 AND token_type = ? AND app_sandbox = ? AND token_hash = ?",
                    values,
                )
                .await?
                .into_rows_result()
                .map_err(query)?
                .maybe_first_row::<(Option<i64>,)>()
                .map_err(query)?;
            if current
                .and_then(|(generation,)| generation)
                .is_some_and(|current| current > version || (live && current == version))
            {
                return Ok(());
            }
            if !live && current == Some((None,)) {
                // A pre-upgrade row can also belong to a reissued endpoint. A missing
                // projection version is insufficient evidence to delete that live reference.
                let endpoint = self
                    .endpoint_row(key)
                    .await?
                    .map(endpoint_from_row)
                    .transpose()?;
                if endpoint
                    .as_ref()
                    .is_some_and(|endpoint| match material_kind {
                        TOKEN_MATERIAL_KIND => endpoint.token_key_version == key_version,
                        SECRET_MATERIAL_KIND => endpoint.secret_key_version == Some(key_version),
                        _ => false,
                    })
                {
                    return Ok(());
                }
            }
            let (tenant_id, app_id, key_version, kind, token_type, sandbox, hash) = values;
            let outcome = match (live, current) {
                (false, None) => return Ok(()),
                (false, Some((previous,))) => self.try_lwt(
                    "DELETE FROM device_token_endpoint_key_version_lookup \
                     WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND material_kind = ? \
                     AND token_type = ? AND app_sandbox = ? AND token_hash = ? IF endpoint_version = ?",
                    (tenant_id, app_id, key_version, kind, token_type, sandbox, hash, previous),
                ).await?,
                (true, None) => self.try_lwt(
                    "INSERT INTO device_token_endpoint_key_version_lookup \
                     (tenant_id, app_id, key_version, material_kind, token_type, app_sandbox, token_hash, endpoint_version) \
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                    (tenant_id, app_id, key_version, kind, token_type, sandbox, hash, version),
                ).await?,
                (true, Some((previous,))) => self.try_lwt(
                    "UPDATE device_token_endpoint_key_version_lookup SET endpoint_version = ? \
                     WHERE tenant_id = ? AND app_id = ? AND key_version = ? AND material_kind = ? \
                     AND token_type = ? AND app_sandbox = ? AND token_hash = ? IF endpoint_version = ?",
                    (version, tenant_id, app_id, key_version, kind, token_type, sandbox, hash, previous),
                ).await?,
            };
            if outcome == LwtOutcome::Applied {
                return Ok(());
            }
        }
        Err(EndpointStoreError::Query(
            "device-token key reference projection is contended".into(),
        ))
    }

    /// Remove only material retired by this generation, even if the hash has been registered again.
    async fn remove_retired_key_references(
        &self,
        key: &DeviceTokenEndpointKey,
        retirement_version: u64,
        token_key_version: u32,
        secret_key_version: Option<u32>,
    ) -> Result<(), EndpointStoreError> {
        self.project_key_version(
            key,
            token_key_version,
            TOKEN_MATERIAL_KIND,
            retirement_version,
            false,
        )
        .await?;
        if let Some(secret_key_version) = secret_key_version {
            self.project_key_version(
                key,
                secret_key_version,
                SECRET_MATERIAL_KIND,
                retirement_version,
                false,
            )
            .await?;
        }
        Ok(())
    }

    /// Add the new generation before removing references it has superseded.
    async fn replace_key_version_lookups(
        &self,
        previous: Option<&DeviceTokenEndpoint>,
        current: &DeviceTokenEndpoint,
    ) -> Result<(), EndpointStoreError> {
        let key = &current.key;
        self.project_key_version(
            key,
            current.token_key_version,
            TOKEN_MATERIAL_KIND,
            current.version,
            true,
        )
        .await?;
        if let Some(secret) = current.secret_key_version {
            self.project_key_version(key, secret, SECRET_MATERIAL_KIND, current.version, true)
                .await?;
        }
        if let Some(previous) = previous {
            if previous.token_key_version != current.token_key_version {
                self.project_key_version(
                    key,
                    previous.token_key_version,
                    TOKEN_MATERIAL_KIND,
                    previous.version,
                    false,
                )
                .await?;
            }
            if previous.secret_key_version != current.secret_key_version {
                if let Some(secret) = previous.secret_key_version {
                    self.project_key_version(
                        key,
                        secret,
                        SECRET_MATERIAL_KIND,
                        previous.version,
                        false,
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }

    async fn apply_mutation_intent_lwt(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<LwtOutcome, EndpointStoreError> {
        let target = &intent.target;
        let owner_snapshot = encode_owner_snapshot(&target.owner_snapshot)?;
        let event_id = intent.intent_id;
        let due_shard = Self::due_shard(event_id);
        let event_kind = outbox_kind_name(intent.outbox_kind()).to_string();
        match (&intent.kind, &intent.previous) {
            (EndpointMutationKind::Register, None) => {
                let version = i64::try_from(target.version).map_err(|_| {
                    EndpointStoreError::Serialization("endpoint version overflow".into())
                })?;
                let retirement_version = version - 1;
                self.try_lwt(
                    "BEGIN UNLOGGED BATCH \
                     INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, encrypted_token, token_key_version, encrypted_secret, secret_key_version, no_muted, owner_snapshot, version, created_at, updated_at, last_mutation_intent_id) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS; \
                     INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at, due_shard, due_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?); \
                     UPDATE device_token_endpoint_aggregate SET version = ? \
                       WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? IF version = ?; \
                     APPLY BATCH",
                    CreateValues {
                        tenant_id: target.key.tenant_id,
                        app_id: target.key.app_id,
                        token_type: target.key.token_type,
                        app_sandbox: target.key.app_sandbox,
                        token_hash: target.key.token_hash.clone(),
                        endpoint_row_kind: ENDPOINT_ROW_KIND.into(),
                        endpoint_row_id: ENDPOINT_ROW_ID,
                        encrypted_token: target.encrypted_token.clone(),
                        token_key_version: i64::from(target.token_key_version),
                        encrypted_secret: target.encrypted_secret.clone(),
                        secret_key_version: target.secret_key_version.map(i64::from),
                        no_muted: target.no_muted,
                        owner_snapshot,
                        version,
                        created_at: target.created_at,
                        updated_at: target.updated_at,
                        last_mutation_intent_id: event_id,
                        outbox_tenant_id: target.key.tenant_id,
                        outbox_app_id: target.key.app_id,
                        outbox_token_type: target.key.token_type,
                        outbox_app_sandbox: target.key.app_sandbox,
                        outbox_token_hash: target.key.token_hash.clone(),
                        outbox_row_kind: OUTBOX_ROW_KIND.into(),
                        outbox_row_id: event_id,
                        event_id,
                        event_kind,
                        event_version: version,
                        event_created_at: target.updated_at,
                        outbox_status: DeviceTokenEndpointOutboxStatus::Pending.as_str().into(),
                        outbox_retry_count: 0,
                        outbox_next_attempt_at: target.updated_at,
                        outbox_due_shard: due_shard,
                        outbox_due_at: target.updated_at,
                        retirement_version,
                        retirement_tenant_id: target.key.tenant_id,
                        retirement_app_id: target.key.app_id,
                        retirement_token_type: target.key.token_type,
                        retirement_app_sandbox: target.key.app_sandbox,
                        retirement_token_hash: target.key.token_hash.clone(),
                        retirement_row_kind: RETIREMENT_ROW_KIND.into(),
                        retirement_row_id: ENDPOINT_ROW_ID,
                        expected_retirement_version: retirement_version,
                    },
                )
                .await
            }
            (EndpointMutationKind::Register, Some(previous)) => self
                .try_lwt(
                    "BEGIN UNLOGGED BATCH \
                     UPDATE device_token_endpoint_aggregate SET encrypted_token = ?, token_key_version = ?, encrypted_secret = ?, secret_key_version = ?, no_muted = ?, owner_snapshot = ?, version = ?, updated_at = ?, last_mutation_intent_id = ? \
                       WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? IF version = ?; \
                     INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at, due_shard, due_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?); \
                     APPLY BATCH",
                    UpdateValues {
                        encrypted_token: target.encrypted_token.clone(),
                        token_key_version: i64::from(target.token_key_version),
                        encrypted_secret: target.encrypted_secret.clone(),
                        secret_key_version: target.secret_key_version.map(i64::from),
                        no_muted: target.no_muted,
                        owner_snapshot,
                        version: i64::try_from(target.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        updated_at: target.updated_at,
                        last_mutation_intent_id: event_id,
                        tenant_id: target.key.tenant_id,
                        app_id: target.key.app_id,
                        token_type: target.key.token_type,
                        app_sandbox: target.key.app_sandbox,
                        token_hash: target.key.token_hash.clone(),
                        endpoint_row_kind: ENDPOINT_ROW_KIND.into(),
                        endpoint_row_id: ENDPOINT_ROW_ID,
                        expected_version: i64::try_from(previous.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        outbox_tenant_id: target.key.tenant_id,
                        outbox_app_id: target.key.app_id,
                        outbox_token_type: target.key.token_type,
                        outbox_app_sandbox: target.key.app_sandbox,
                        outbox_token_hash: target.key.token_hash.clone(),
                        outbox_row_kind: OUTBOX_ROW_KIND.into(),
                        outbox_row_id: event_id,
                        event_id,
                        event_kind,
                        event_version: i64::try_from(target.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        event_created_at: target.updated_at,
                        outbox_status: DeviceTokenEndpointOutboxStatus::Pending.as_str().into(),
                        outbox_retry_count: 0,
                        outbox_next_attempt_at: target.updated_at,
                        outbox_due_shard: due_shard,
                        outbox_due_at: target.updated_at,
                    },
                )
                .await,
            (EndpointMutationKind::Reencrypt, Some(previous)) => self
                .try_lwt(
                    "BEGIN UNLOGGED BATCH \
                     UPDATE device_token_endpoint_aggregate SET encrypted_token = ?, token_key_version = ?, encrypted_secret = ?, secret_key_version = ?, version = ?, updated_at = ?, last_mutation_intent_id = ? \
                       WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? IF version = ?; \
                     INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at, due_shard, due_at) \
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?); \
                     APPLY BATCH",
                    ReencryptValues {
                        encrypted_token: target.encrypted_token.clone(),
                        token_key_version: i64::from(target.token_key_version),
                        encrypted_secret: target.encrypted_secret.clone(),
                        secret_key_version: target.secret_key_version.map(i64::from),
                        version: i64::try_from(target.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        updated_at: target.updated_at,
                        last_mutation_intent_id: event_id,
                        tenant_id: target.key.tenant_id,
                        app_id: target.key.app_id,
                        token_type: target.key.token_type,
                        app_sandbox: target.key.app_sandbox,
                        token_hash: target.key.token_hash.clone(),
                        endpoint_row_kind: ENDPOINT_ROW_KIND.into(),
                        endpoint_row_id: ENDPOINT_ROW_ID,
                        expected_version: i64::try_from(previous.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        outbox_tenant_id: target.key.tenant_id,
                        outbox_app_id: target.key.app_id,
                        outbox_token_type: target.key.token_type,
                        outbox_app_sandbox: target.key.app_sandbox,
                        outbox_token_hash: target.key.token_hash.clone(),
                        outbox_row_kind: OUTBOX_ROW_KIND.into(),
                        outbox_row_id: event_id,
                        event_id,
                        event_kind,
                        event_version: i64::try_from(target.version).map_err(|_| {
                            EndpointStoreError::Serialization("endpoint version overflow".into())
                        })?,
                        event_created_at: target.updated_at,
                        outbox_status: DeviceTokenEndpointOutboxStatus::Pending.as_str().into(),
                        outbox_retry_count: 0,
                        outbox_next_attempt_at: target.updated_at,
                        outbox_due_shard: due_shard,
                        outbox_due_at: target.updated_at,
                    },
                )
                .await,
            (EndpointMutationKind::Reencrypt, None) => Err(EndpointStoreError::Serialization(
                "re-encryption intent must have a prior endpoint".into(),
            )),
        }
    }

    async fn complete_ready_intent(
        &self,
        intent: &EndpointMutationIntent,
        project_target: bool,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        self.write_outbox_locators(
            &intent.target.key,
            intent.intent_id,
            intent.target.updated_at,
        )
        .await?;
        if project_target {
            self.replace_key_version_lookups(intent.previous.as_ref(), &intent.target)
                .await?;
            self.replace_owner_lookups(
                &intent.target.key,
                &intent
                    .previous
                    .as_ref()
                    .map(|endpoint| endpoint.owner_snapshot.clone())
                    .unwrap_or_default(),
                &intent.target.owner_snapshot,
            )
            .await?;
        }
        if !self
            .transition_mutation_intent(intent.intent_id, INTENT_READY, INTENT_COMPLETED)
            .await?
        {
            let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
            if phase != INTENT_COMPLETED {
                return Err(EndpointStoreError::Query(
                    "device-token mutation intent changed before completion".into(),
                ));
            }
        }
        self.release_intent_reservations(intent, true).await?;
        Ok(intent.target.clone())
    }

    async fn cancel_ready_intent(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<(), EndpointStoreError> {
        if !self
            .transition_mutation_intent(intent.intent_id, INTENT_READY, INTENT_CANCELLED)
            .await?
        {
            let (phase, _) = self.load_mutation_intent(intent.intent_id).await?;
            if phase != INTENT_CANCELLED {
                return Err(EndpointStoreError::Query(
                    "device-token mutation intent changed before cancellation".into(),
                ));
            }
        }
        self.release_intent_reservations(intent, false).await
    }

    async fn execute_ready_intent(
        &self,
        intent: &EndpointMutationIntent,
    ) -> Result<ReadyIntentExecution, EndpointStoreError> {
        for attempt in 0..LWT_MAX_ATTEMPTS {
            let row = self.endpoint_row(&intent.target.key).await?;
            let last_intent_id = row.as_ref().and_then(|row| row.last_mutation_intent_id);
            let current = row.map(endpoint_from_row).transpose()?;
            if current
                .as_ref()
                .is_some_and(|current| intent.target_matches(current))
            {
                if last_intent_id != Some(intent.intent_id) {
                    return Err(EndpointStoreError::Serialization(
                        "device-token intent target lacks its endpoint fence".into(),
                    ));
                }
                return self
                    .complete_ready_intent(intent, true)
                    .await
                    .map(ReadyIntentExecution::Completed);
            }
            if intent.can_apply_to(current.as_ref())
                && (current.is_some()
                    || self.ensure_retirement_version(&intent.target.key).await?
                        == intent.target.version - 1)
            {
                // Applied or rejected: the next pass reads the row back. Unknown (D-SCY-05): back off first,
                // then the read-back sees either our target (fenced by last_mutation_intent_id) or the winner.
                if self.apply_mutation_intent_lwt(intent).await? == LwtOutcome::Unknown {
                    tracing::debug!(attempt, intent_id = %intent.intent_id, "endpoint CAS outcome unknown; reading back");
                    lwt_backoff(attempt + 1).await;
                }
                continue;
            }
            if self.outbox_row(intent.intent_id).await?.is_none() {
                self.cancel_ready_intent(intent).await?;
                return Err(EndpointStoreError::Validation(
                    "endpoint version or material conflict".into(),
                ));
            }
            if current.is_none() {
                // A later removal deleted the committed endpoint. Retain the event without restoring its lookups.
                return self
                    .complete_ready_intent(intent, false)
                    .await
                    .map(ReadyIntentExecution::Completed);
            }
            let Some(last_intent_id) = last_intent_id else {
                return Err(EndpointStoreError::Serialization(
                    "committed device-token intent has no endpoint fence".into(),
                ));
            };
            if last_intent_id == intent.intent_id {
                return Err(EndpointStoreError::Serialization(
                    "committed device-token intent target differs from its endpoint".into(),
                ));
            }
            return Ok(ReadyIntentExecution::Superseded(last_intent_id));
        }
        Err(EndpointStoreError::Validation(
            "endpoint mutation CAS conflict".into(),
        ))
    }

    async fn recover_mutation_intent(&self, intent_id: Uuid) -> Result<(), EndpointStoreError> {
        let mut pending = Vec::new();
        let mut next_intent_id = intent_id;
        for _ in 0..16 {
            let (phase, intent) = self.load_mutation_intent(next_intent_id).await?;
            match phase.as_str() {
                INTENT_PREPARING => {
                    self.cancel_preparing_intent(&intent).await?;
                    break;
                }
                INTENT_READY => match self.execute_ready_intent(&intent).await? {
                    ReadyIntentExecution::Completed(_) => break,
                    ReadyIntentExecution::Superseded(newer_intent_id) => {
                        pending.push(intent);
                        next_intent_id = newer_intent_id;
                    }
                },
                INTENT_COMPLETED => {
                    self.release_intent_reservations(&intent, true).await?;
                    break;
                }
                INTENT_CANCELLED => {
                    self.release_intent_reservations(&intent, false).await?;
                    break;
                }
                _ => {
                    return Err(EndpointStoreError::Serialization(
                        "unknown device-token mutation intent phase".into(),
                    ));
                }
            }
        }
        if pending.len() == 16 {
            return Err(EndpointStoreError::Query(
                "device-token mutation intent supersession chain is too deep".into(),
            ));
        }
        for intent in pending.into_iter().rev() {
            self.complete_ready_intent(&intent, false).await?;
        }
        Ok(())
    }

    async fn endpoint_after_recovery(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
        let row = self.endpoint_row(key).await?;
        if let Some(intent_id) = row.as_ref().and_then(|row| row.last_mutation_intent_id) {
            self.recover_mutation_intent(intent_id).await?;
            return self
                .endpoint_row(key)
                .await?
                .map(endpoint_from_row)
                .transpose();
        }
        row.map(endpoint_from_row).transpose()
    }
}

impl ScyllaDeviceTokenEndpoints {
    /// Validation failures that only mean "another writer advanced the endpoint concurrently".
    /// An unconditional register (no expected version) retries them against the new version,
    /// as PostgreSQL serializes such writers in one transaction (D-SCY-05, O-6 shared contract).
    fn is_concurrent_writer_conflict(error: &EndpointStoreError) -> bool {
        matches!(
            error,
            EndpointStoreError::Validation(message)
                if message == "endpoint version or material conflict"
                    || message == "endpoint mutation CAS conflict"
                    || message == "device-token mutation reservation conflict"
                    || message == "device-token mutation intent was cancelled before endpoint mutation"
        )
    }

    /// One register attempt against the endpoint version read at its start.
    async fn register_once(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        request.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let key = request.key.clone();
        let current = self.endpoint_after_recovery(&key).await?;
        if request.expected_version.is_some_and(|version| {
            current
                .as_ref()
                .is_none_or(|endpoint| endpoint.version != version)
        }) {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
        if let Some(endpoint) = current.as_ref() {
            if endpoint.encrypted_token == request.encrypted_token
                && endpoint.token_key_version == request.token_key_version
                && endpoint.encrypted_secret == request.encrypted_secret
                && endpoint.secret_key_version == request.secret_key_version
                && endpoint.no_muted == request.no_muted
                && endpoint.owner_snapshot == request.owner_snapshot
            {
                self.replace_owner_lookups(
                    &key,
                    &endpoint.owner_snapshot,
                    &endpoint.owner_snapshot,
                )
                .await?;
                self.replace_key_version_lookups(None, endpoint).await?;
                return Ok(endpoint.clone());
            }
        }
        let intent = self.prepare_registration(request, current).await?;
        self.begin_mutation_intent(&intent).await?;
        match self.execute_ready_intent(&intent).await? {
            ReadyIntentExecution::Completed(endpoint) => Ok(endpoint),
            ReadyIntentExecution::Superseded(_) => {
                self.recover_mutation_intent(intent.intent_id).await?;
                Ok(intent.target)
            }
        }
    }

    /// Prepare a fixed physical generation before publishing any registration.
    async fn prepare_registration(
        &self,
        request: RegisterDeviceTokenEndpoint,
        current: Option<DeviceTokenEndpoint>,
    ) -> Result<EndpointMutationIntent, EndpointStoreError> {
        let key = request.key.clone();
        let now = scylla_timestamp(Utc::now());
        let prior_version = match current.as_ref() {
            Some(endpoint) => endpoint.version,
            None => self.ensure_retirement_version(&key).await?,
        };
        let version = prior_version
            .checked_add(1)
            .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))?;
        Ok(EndpointMutationIntent {
            intent_id: Uuid::new_v4(),
            kind: EndpointMutationKind::Register,
            previous: current.clone(),
            target: DeviceTokenEndpoint {
                key,
                encrypted_token: request.encrypted_token,
                token_key_version: request.token_key_version,
                encrypted_secret: request.encrypted_secret,
                secret_key_version: request.secret_key_version,
                no_muted: request.no_muted,
                owner_snapshot: request.owner_snapshot,
                version,
                created_at: current.as_ref().map_or(now, |endpoint| endpoint.created_at),
                updated_at: now,
            },
        })
    }

    /// Persist an ownership reduction and its invalidation in the physical partition.
    async fn persist_owner_reduction(
        &self,
        current: &DeviceTokenEndpoint,
        remaining: &BTreeSet<DeviceTokenOwnerRelation>,
        event_id: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), EndpointStoreError> {
        let key = &current.key;
        // A legacy live endpoint may have reused a version from an earlier incarnation.
        let prior_version = if remaining.is_empty() {
            current
                .version
                .max(self.ensure_retirement_version(key).await?)
        } else {
            current.version
        };
        let version = prior_version
            .checked_add(1)
            .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))?;
        let persisted_version = i64::try_from(version)
            .map_err(|_| EndpointStoreError::Serialization("endpoint version overflow".into()))?;
        let kind = if remaining.is_empty() {
            DeviceTokenEndpointOutboxKind::EndpointRemoved
        } else {
            DeviceTokenEndpointOutboxKind::OwnerRemoved
        };
        let applied = if remaining.is_empty() {
            self.apply_lwt(
                "BEGIN UNLOGGED BATCH \
                 DELETE FROM device_token_endpoint_aggregate \
                   WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? IF version = ?; \
                 INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at, due_shard, due_at, token_key_version, secret_key_version) \
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?); \
                 INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, version) \
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?); \
                 APPLY BATCH",
                DeleteValues {
                    tenant_id: key.tenant_id,
                    app_id: key.app_id,
                    token_type: key.token_type,
                    app_sandbox: key.app_sandbox,
                    token_hash: key.token_hash.clone(),
                    endpoint_row_kind: ENDPOINT_ROW_KIND.into(),
                    endpoint_row_id: ENDPOINT_ROW_ID,
                    expected_version: i64::try_from(current.version).map_err(|_| {
                        EndpointStoreError::Serialization("endpoint version overflow".into())
                    })?,
                    outbox_tenant_id: key.tenant_id,
                    outbox_app_id: key.app_id,
                    outbox_token_type: key.token_type,
                    outbox_app_sandbox: key.app_sandbox,
                    outbox_token_hash: key.token_hash.clone(),
                    outbox_row_kind: OUTBOX_ROW_KIND.into(),
                    outbox_row_id: event_id,
                    event_id,
                    event_kind: outbox_kind_name(kind).into(),
                    event_version: persisted_version,
                    event_created_at: now,
                    outbox_status: DeviceTokenEndpointOutboxStatus::Pending.as_str().into(),
                    outbox_retry_count: 0,
                    outbox_next_attempt_at: now,
                    outbox_due_shard: Self::due_shard(event_id),
                    outbox_due_at: now,
                    retired_token_key_version: i64::from(current.token_key_version),
                    retired_secret_key_version: current.secret_key_version.map(i64::from),
                    retirement_tenant_id: key.tenant_id,
                    retirement_app_id: key.app_id,
                    retirement_token_type: key.token_type,
                    retirement_app_sandbox: key.app_sandbox,
                    retirement_token_hash: key.token_hash.clone(),
                    retirement_row_kind: RETIREMENT_ROW_KIND.into(),
                    retirement_row_id: ENDPOINT_ROW_ID,
                    retirement_version: persisted_version,
                },
            )
            .await?
        } else {
            let owner_snapshot = encode_owner_snapshot(remaining)?;
            self.apply_lwt(
                "BEGIN UNLOGGED BATCH \
                 UPDATE device_token_endpoint_aggregate SET owner_snapshot = ?, version = ?, updated_at = ? \
                   WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? IF version = ?; \
                 INSERT INTO device_token_endpoint_aggregate (tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id, event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at, due_shard, due_at) \
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?); \
                 APPLY BATCH",
                RemoveOwnerValues {
                    owner_snapshot,
                    version: persisted_version,
                    updated_at: now,
                    tenant_id: key.tenant_id,
                    app_id: key.app_id,
                    token_type: key.token_type,
                    app_sandbox: key.app_sandbox,
                    token_hash: key.token_hash.clone(),
                    endpoint_row_kind: ENDPOINT_ROW_KIND.into(),
                    endpoint_row_id: ENDPOINT_ROW_ID,
                    expected_version: i64::try_from(current.version).map_err(|_| {
                        EndpointStoreError::Serialization("endpoint version overflow".into())
                    })?,
                    outbox_tenant_id: key.tenant_id,
                    outbox_app_id: key.app_id,
                    outbox_token_type: key.token_type,
                    outbox_app_sandbox: key.app_sandbox,
                    outbox_token_hash: key.token_hash.clone(),
                    outbox_row_kind: OUTBOX_ROW_KIND.into(),
                    outbox_row_id: event_id,
                    event_id,
                    event_kind: outbox_kind_name(kind).into(),
                    event_version: persisted_version,
                    event_created_at: now,
                    outbox_status: DeviceTokenEndpointOutboxStatus::Pending.as_str().into(),
                    outbox_retry_count: 0,
                    outbox_next_attempt_at: now,
                    outbox_due_shard: Self::due_shard(event_id),
                    outbox_due_at: now,
                },
            )
            .await?
        };
        if !applied {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
        self.write_outbox_locators(key, event_id, now).await?;
        if remaining.is_empty() {
            self.remove_retired_key_references(
                key,
                version,
                current.token_key_version,
                current.secret_key_version,
            )
            .await?;
        }
        self.replace_owner_lookups(key, &current.owner_snapshot, remaining)
            .await?;
        Ok(())
    }
}

impl ScyllaDeviceTokenEndpoints {
    /// Registers an endpoint through the shared store.
    pub async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        // A fenced register (expected_version) reports a concurrent winner as a conflict; an unconditional
        // one re-reads and applies on top of the winner, bounded like the other contended LWT steps.
        let unconditional = request.expected_version.is_none();
        let mut attempt = 0;
        loop {
            match self.register_once(request.clone()).await {
                Err(error)
                    if unconditional
                        && attempt + 1 < LWT_MAX_ATTEMPTS
                        && Self::is_concurrent_writer_conflict(&error) =>
                {
                    attempt += 1;
                    tracing::debug!(attempt, error = %error, "unconditional endpoint register retries after a concurrent writer");
                    lwt_backoff(attempt).await;
                }
                result => return result,
            }
        }
    }

    /// Applies device-scoped registration and rotation.
    pub async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        self.register_current_slot(request).await
    }

    /// Replaces an endpoint’s encrypted material under its version fence.
    pub async fn reencrypt(
        &self,
        request: ReencryptDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
        request.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let key = request.key.clone();
        let current = self.endpoint_after_recovery(&key).await?.ok_or_else(|| {
            EndpointStoreError::NotFound("device-token endpoint was not found".into())
        })?;
        if current.version != request.expected_version
            || current.token_key_version != request.expected_token_key_version
            || current.secret_key_version != request.expected_secret_key_version
        {
            return Err(EndpointStoreError::Validation(
                "endpoint or material version conflict".into(),
            ));
        }
        let version = current
            .version
            .checked_add(1)
            .ok_or_else(|| EndpointStoreError::Internal("endpoint version overflow".into()))?;
        let now = scylla_timestamp(Utc::now());
        let intent = EndpointMutationIntent {
            intent_id: Uuid::new_v4(),
            kind: EndpointMutationKind::Reencrypt,
            previous: Some(current.clone()),
            target: DeviceTokenEndpoint {
                key,
                encrypted_token: request.encrypted_token,
                token_key_version: request.token_key_version,
                encrypted_secret: request.encrypted_secret,
                secret_key_version: request.secret_key_version,
                no_muted: current.no_muted,
                owner_snapshot: current.owner_snapshot.clone(),
                version,
                created_at: current.created_at,
                updated_at: now,
            },
        };
        self.begin_mutation_intent(&intent).await?;
        match self.execute_ready_intent(&intent).await? {
            ReadyIntentExecution::Completed(endpoint) => Ok(endpoint),
            ReadyIntentExecution::Superseded(_) => {
                self.recover_mutation_intent(intent.intent_id).await?;
                Ok(intent.target)
            }
        }
    }

    /// Removes the caller from the matched endpoint.
    pub async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        caller.validate().map_err(EndpointStoreError::Validation)?;
        if owner_snapshot.is_empty() || !owner_snapshot.contains(&caller) {
            return Err(EndpointStoreError::Validation(
                "owner snapshot must contain caller relation".into(),
            ));
        }
        for owner in &owner_snapshot {
            owner.validate().map_err(EndpointStoreError::Validation)?;
        }
        self.init_schema().await?;
        let Some(current) = self.endpoint_after_recovery(key).await? else {
            return Ok(false);
        };
        if expected_version.is_some_and(|version| version != current.version) {
            return Err(EndpointStoreError::Validation(
                "endpoint version conflict".into(),
            ));
        }
        if !current.owner_snapshot.contains(&caller) {
            return Ok(false);
        }
        if current.owner_snapshot != owner_snapshot {
            return Err(EndpointStoreError::Validation(
                "owner snapshot conflict".into(),
            ));
        }

        let mut remaining = current.owner_snapshot.clone();
        remaining.remove(&caller);
        self.persist_owner_reduction(
            &current,
            &remaining,
            Uuid::new_v4(),
            scylla_timestamp(Utc::now()),
        )
        .await?;
        Ok(true)
    }

    /// Looks up one endpoint by its complete key.
    pub async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        self.endpoint_row(key)
            .await?
            .map(endpoint_from_row)
            .transpose()
    }

    /// Looks up endpoints attached to one owner.
    pub async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, user_id, device_id, token_type, app_sandbox, token_hash \
                 FROM device_token_endpoint_owner_lookup \
                 WHERE tenant_id = ? AND app_id = ? AND user_id = ? AND device_id = ?",
                (
                    scope.tenant_id,
                    scope.app_id,
                    scope.owner.user_id,
                    scope.owner.device_id,
                ),
            )
            .await?;
        let rows = result
            .into_rows_result()
            .map_err(query)?
            .rows::<OwnerLookupRow>()
            .map_err(query)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(query)?;
        let mut keys = BTreeSet::new();
        for row in rows {
            if row.tenant_id != scope.tenant_id
                || row.app_id != scope.app_id
                || row.user_id != scope.owner.user_id
                || row.device_id != scope.owner.device_id
            {
                return Err(EndpointStoreError::Serialization(
                    "owner lookup returned an endpoint outside its requested scope".into(),
                ));
            }
            let key = DeviceTokenEndpointKey {
                tenant_id: row.tenant_id,
                app_id: row.app_id,
                token_type: row.token_type,
                app_sandbox: row.app_sandbox,
                token_hash: row.token_hash,
            };
            key.validate().map_err(EndpointStoreError::Serialization)?;
            keys.insert(key);
        }
        self.visible_owner_endpoints(scope, keys).await
    }

    /// Looks up endpoints using the given key version.
    pub async fn list_for_key_version(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, key_version, material_kind, token_type, app_sandbox, token_hash \
                 FROM device_token_endpoint_key_version_lookup \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ?",
                (scope.tenant_id, scope.app_id, i64::from(scope.key_version)),
            )
            .await?;
        let rows = result
            .into_rows_result()
            .map_err(query)?
            .rows::<KeyVersionLookupRow>()
            .map_err(query)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(query)?;
        let mut endpoints = Vec::new();
        let mut seen = BTreeSet::new();
        for row in rows {
            if row.tenant_id != scope.tenant_id
                || row.app_id != scope.app_id
                || row.key_version != i64::from(scope.key_version)
                || !matches!(
                    row.material_kind.as_str(),
                    TOKEN_MATERIAL_KIND | SECRET_MATERIAL_KIND
                )
            {
                return Err(EndpointStoreError::Serialization(
                    "key-version lookup returned an endpoint outside its requested scope".into(),
                ));
            }
            let key = DeviceTokenEndpointKey {
                tenant_id: row.tenant_id,
                app_id: row.app_id,
                token_type: row.token_type,
                app_sandbox: row.app_sandbox,
                token_hash: row.token_hash,
            };
            key.validate().map_err(EndpointStoreError::Serialization)?;
            if !seen.insert(key.clone()) {
                continue;
            }
            let Some(endpoint) = self
                .endpoint_row(&key)
                .await?
                .map(endpoint_from_row)
                .transpose()?
            else {
                return Err(EndpointStoreError::Serialization(
                    "key-version lookup references a missing endpoint".into(),
                ));
            };
            if endpoint.token_key_version != scope.key_version
                && endpoint.secret_key_version != Some(scope.key_version)
            {
                return Err(EndpointStoreError::Serialization(
                    "key-version lookup references an endpoint with a different version".into(),
                ));
            }
            endpoints.push(endpoint);
        }
        endpoints.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(endpoints)
    }

    /// Records an auditable empty-reference proof.
    pub async fn record_empty_key_version_proof(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        now: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementAudit, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        if self.retirement_freeze(scope).await?.is_none() {
            return Err(EndpointStoreError::Validation(
                "device-token key retirement writer freeze is required".into(),
            ));
        }
        let now = scylla_timestamp(now);
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, key_version, material_kind, token_type, app_sandbox, token_hash \
                 FROM device_token_endpoint_key_version_lookup \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ?",
                (scope.tenant_id, scope.app_id, i64::from(scope.key_version)),
            )
            .await?;
        let rows = result
            .into_rows_result()
            .map_err(query)?
            .rows::<KeyVersionLookupRow>()
            .map_err(query)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(query)?;
        if let Some(row) = rows.into_iter().next() {
            if row.tenant_id != scope.tenant_id
                || row.app_id != scope.app_id
                || row.key_version != i64::from(scope.key_version)
                || !matches!(
                    row.material_kind.as_str(),
                    TOKEN_MATERIAL_KIND | SECRET_MATERIAL_KIND
                )
            {
                return Err(EndpointStoreError::Serialization(
                    "key-version lookup returned an endpoint outside its requested scope".into(),
                ));
            }
            return Err(EndpointStoreError::Validation(
                "device-token key version still has endpoint references".into(),
            ));
        }
        let audit = DeviceTokenKeyRetirementAudit {
            event_id: Uuid::new_v4(),
            scope: *scope,
            reference_count: 0,
            created_at: DateTime::<Utc>::from_timestamp_millis(now.timestamp_millis()).ok_or_else(
                || {
                    EndpointStoreError::Serialization(
                        "device-token retirement audit timestamp overflow".into(),
                    )
                },
            )?,
        };
        self.session
            .query_unpaged(
                "INSERT INTO device_token_key_retirement_audit \
                 (tenant_id, app_id, key_version, created_at, event_id, reference_count) \
                 VALUES (?, ?, ?, ?, ?, ?)",
                (
                    scope.tenant_id,
                    scope.app_id,
                    i64::from(scope.key_version),
                    now,
                    audit.event_id,
                    0_i64,
                ),
            )
            .await?;
        Ok(audit)
    }

    /// Reads the recorded retirement proofs.
    pub async fn list_key_retirement_audits(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
    ) -> Result<Vec<DeviceTokenKeyRetirementAudit>, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT event_id, tenant_id, app_id, key_version, reference_count, created_at \
                 FROM device_token_key_retirement_audit \
                 WHERE tenant_id = ? AND app_id = ? AND key_version = ?",
                (scope.tenant_id, scope.app_id, i64::from(scope.key_version)),
            )
            .await?;
        let mut audits = result
            .into_rows_result()
            .map_err(query)?
            .rows::<RetirementAuditRow>()
            .map_err(query)?
            .map(|row| {
                let row = row.map_err(query)?;
                if row.event_id.is_nil()
                    || row.tenant_id != scope.tenant_id
                    || row.app_id != scope.app_id
                    || row.key_version != i64::from(scope.key_version)
                    || row.reference_count != 0
                {
                    return Err(EndpointStoreError::Serialization(
                        "retirement audit returned an invalid scope or reference count".into(),
                    ));
                }
                Ok(DeviceTokenKeyRetirementAudit {
                    event_id: row.event_id,
                    scope: *scope,
                    reference_count: 0,
                    created_at: row.created_at,
                })
            })
            .collect::<Result<Vec<_>, EndpointStoreError>>()?;
        audits.sort_by_key(|audit| (audit.created_at, audit.event_id));
        Ok(audits)
    }

    /// Freezes writes to the key version.
    pub async fn acquire_key_retirement_freeze(
        &self,
        scope: &DeviceTokenEndpointKeyVersionScope,
        owner: &str,
        started_at: DateTime<Utc>,
    ) -> Result<DeviceTokenKeyRetirementFreeze, EndpointStoreError> {
        scope.validate().map_err(EndpointStoreError::Validation)?;
        if owner.trim().is_empty() || owner.len() > 255 {
            return Err(EndpointStoreError::Validation(
                "freeze owner must be 1..=255 bytes".into(),
            ));
        }
        self.init_schema().await?;
        self.recover_scope_intents(scope).await?;
        let owner = owner.to_string();
        let started_at = scylla_timestamp(started_at);
        for _ in 0..8 {
            let current = self.retirement_freeze_record(scope).await?;
            let (expected_generation, expected_active, expected_pending, next_generation) =
                match current.as_ref() {
                    Some(row) => {
                        let generation = u64::try_from(row.generation).map_err(|_| {
                            EndpointStoreError::Serialization(
                                "invalid device-token freeze generation".into(),
                            )
                        })?;
                        if row
                            .pending_mutation_ids
                            .as_ref()
                            .is_some_and(|pending| !pending.is_empty())
                        {
                            return Err(EndpointStoreError::Validation(
                                "device-token key retirement writer intent is pending".into(),
                            ));
                        }
                        if row.active && generation == 0 {
                            return Err(EndpointStoreError::Serialization(
                                "invalid device-token freeze generation".into(),
                            ));
                        }
                        (
                            Some(row.generation),
                            Some(row.active),
                            row.pending_mutation_ids.clone(),
                            generation.checked_add(1).ok_or_else(|| {
                                EndpointStoreError::Internal(
                                    "device-token freeze generation overflow".into(),
                                )
                            })?,
                        )
                    }
                    None => (None, None, None, 1),
                };
            let persisted_generation = i64::try_from(next_generation).map_err(|_| {
                EndpointStoreError::Serialization("device-token freeze generation overflow".into())
            })?;
            let applied = match expected_generation {
                Some(expected) => {
                    let expected_active = expected_active.ok_or_else(|| {
                        EndpointStoreError::Serialization(
                            "device-token freeze row is missing its active state".into(),
                        )
                    })?;
                    self.apply_lwt(
                        "UPDATE device_token_key_retirement_freeze SET generation = ?, owner = ?, started_at = ?, active = ?, pending_mutation_ids = ? \
                         WHERE tenant_id = ? AND app_id = ? AND key_version = ? \
                         IF generation = ? AND active = ? AND pending_mutation_ids = ?",
                        (
                            persisted_generation,
                            owner.as_str(),
                            started_at,
                            true,
                            BTreeSet::<Uuid>::new(),
                            scope.tenant_id,
                            scope.app_id,
                            i64::from(scope.key_version),
                            expected,
                            expected_active,
                            expected_pending,
                        ),
                    )
                    .await?
                }
                None => {
                    self.apply_lwt(
                        "INSERT INTO device_token_key_retirement_freeze \
                         (tenant_id, app_id, key_version, generation, owner, started_at, active, pending_mutation_ids) \
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?) IF NOT EXISTS",
                        (
                            scope.tenant_id,
                            scope.app_id,
                            i64::from(scope.key_version),
                            persisted_generation,
                            owner.as_str(),
                            started_at,
                            true,
                            BTreeSet::<Uuid>::new(),
                        ),
                    )
                    .await?
                }
            };
            if applied {
                return Ok(DeviceTokenKeyRetirementFreeze {
                    scope: *scope,
                    generation: next_generation,
                    owner,
                    started_at,
                });
            }
        }
        Err(EndpointStoreError::Validation(
            "device-token key retirement freeze acquisition conflict".into(),
        ))
    }

    /// Releases the matching key-version freeze.
    pub async fn release_key_retirement_freeze(
        &self,
        freeze: &DeviceTokenKeyRetirementFreeze,
    ) -> Result<bool, EndpointStoreError> {
        freeze.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let Some(current) = self.retirement_freeze_record(&freeze.scope).await? else {
            return Ok(false);
        };
        if current
            .pending_mutation_ids
            .as_ref()
            .is_some_and(|pending| !pending.is_empty())
        {
            return Err(EndpointStoreError::Serialization(
                "active device-token freeze has pending writer intents".into(),
            ));
        }
        let generation = i64::try_from(freeze.generation).map_err(|_| {
            EndpointStoreError::Serialization("device-token freeze generation overflow".into())
        })?;
        self.apply_lwt(
            "UPDATE device_token_key_retirement_freeze SET active = ?, pending_mutation_ids = ? \
             WHERE tenant_id = ? AND app_id = ? AND key_version = ? \
             IF generation = ? AND owner = ? AND started_at = ? AND active = ? AND pending_mutation_ids = ?",
            (
                false,
                BTreeSet::<Uuid>::new(),
                freeze.scope.tenant_id,
                freeze.scope.app_id,
                i64::from(freeze.scope.key_version),
                generation,
                freeze.owner.as_str(),
                freeze.started_at,
                true,
                current.pending_mutation_ids,
            ),
        )
        .await
    }

    /// Reads an endpoint’s committed invalidation events.
    pub async fn list_outbox(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, EndpointStoreError> {
        key.validate().map_err(EndpointStoreError::Validation)?;
        self.init_schema().await?;
        let result = self
            .session
            .query_unpaged(
                "SELECT tenant_id, app_id, token_type, app_sandbox, token_hash, row_kind, row_id,\
                 encrypted_token, token_key_version, encrypted_secret, secret_key_version, no_muted, owner_snapshot, version, created_at, updated_at, last_mutation_intent_id,\
                 event_id, event_kind, event_version, event_created_at, status, retry_count, next_attempt_at,\
                 lease_owner, lease_token, lease_expires_at, last_error, delivered_at, due_shard, due_at \
                 FROM device_token_endpoint_aggregate \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? \
                 AND row_kind = ?",
                (
                    key.tenant_id,
                    key.app_id,
                    key.token_type,
                    key.app_sandbox,
                    key.token_hash.as_str(),
                    OUTBOX_ROW_KIND,
                ),
            )
            .await?;
        let mut events = result
            .into_rows_result()
            .map_err(query)?
            .rows::<AggregateRow>()
            .map_err(query)?
            .map(|row| row.map_err(query).and_then(outbox_from_row))
            .collect::<Result<Vec<_>, _>>()?;
        events.sort_by_key(|event| event.version);
        Ok(events)
    }

    /// Claims due invalidation events.
    pub async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, EndpointStoreError> {
        if lease_owner.trim().is_empty() || lease_duration.is_zero() || limit == 0 {
            return Err(EndpointStoreError::Validation(
                "invalid device-token endpoint outbox lease request".into(),
            ));
        }
        self.init_schema().await?;
        let now = scylla_timestamp(now);
        let lease_expires_at = now
            .checked_add_signed(
                chrono::Duration::from_std(lease_duration)
                    .map_err(|error| EndpointStoreError::Validation(error.to_string()))?,
            )
            .ok_or_else(|| EndpointStoreError::Validation("outbox lease overflow".into()))?;
        let mut candidates = Vec::new();
        for shard in 0..DUE_SHARD_COUNT {
            let result = self
                .session
                .query_unpaged(
                    "SELECT due_shard, due_at, event_id FROM device_token_endpoint_outbox_due \
                     WHERE due_shard = ? AND due_at <= ? LIMIT ?",
                    (shard, now, limit as i32),
                )
                .await?;
            let due_rows = result
                .into_rows_result()
                .map_err(query)?
                .rows::<DueLocatorRow>()
                .map_err(query)?
                .collect::<Result<Vec<_>, _>>()
                .map_err(query)?;
            for due_row in due_rows {
                if let Some(row) = self.outbox_row(due_row.event_id).await? {
                    candidates.push((due_row, row));
                }
            }
            if candidates.len() >= limit {
                break;
            }
        }

        let mut claimed = Vec::new();
        for (locator, row) in candidates {
            if claimed.len() >= limit {
                break;
            }
            let event = outbox_from_row(row)?;
            if locator.due_shard != Self::due_shard(event.event_id) {
                return Err(EndpointStoreError::Serialization(
                    "endpoint outbox locator shard does not match event id".into(),
                ));
            }
            if event.status == DeviceTokenEndpointOutboxStatus::Delivered {
                self.move_due_locator(event.event_id, locator.due_at, None)
                    .await?;
                continue;
            }
            let source = outbox_source_from_event(&event, locator.due_at)?;
            let due_at = match event.status {
                DeviceTokenEndpointOutboxStatus::Pending => event.next_attempt_at,
                DeviceTokenEndpointOutboxStatus::Leased => {
                    event.lease_expires_at.ok_or_else(|| {
                        EndpointStoreError::Serialization(
                            "leased endpoint outbox row is missing lease_expires_at".into(),
                        )
                    })?
                }
                DeviceTokenEndpointOutboxStatus::Delivered => continue,
            };
            if source.due_at != due_at {
                return Err(EndpointStoreError::Serialization(
                    "endpoint outbox due locator does not match event state".into(),
                ));
            }
            if due_at > now {
                continue;
            }
            let lease_token = Uuid::new_v4();
            let applied = self
                .apply_lwt(
                    "UPDATE device_token_endpoint_aggregate SET status = ?, lease_owner = ?, lease_token = ?, lease_expires_at = ?, last_error = null, due_at = ? \
                     WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? \
                     IF status = ? AND due_at = ?",
                    (
                        DeviceTokenEndpointOutboxStatus::Leased.as_str(),
                        lease_owner,
                        lease_token,
                        lease_expires_at,
                        lease_expires_at,
                        source.tenant_id,
                        source.app_id,
                        source.token_type,
                        source.app_sandbox,
                        source.token_hash,
                        OUTBOX_ROW_KIND,
                        source.row_id,
                        event.status.as_str(),
                        due_at,
                    ),
                )
                .await?;
            if applied {
                self.move_due_locator(event.event_id, source.due_at, Some(lease_expires_at))
                    .await?;
                let mut event = event;
                event.status = DeviceTokenEndpointOutboxStatus::Leased;
                event.lease_owner = Some(lease_owner.into());
                event.lease_token = Some(lease_token);
                event.lease_expires_at = Some(lease_expires_at);
                event.last_error = None;
                claimed.push(event);
            }
        }
        Ok(claimed)
    }

    /// Reschedules an event whose delivery failed.
    pub async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), EndpointStoreError> {
        self.init_schema().await?;
        let lease_token = Self::lease_token(lease_owner, lease_token)?;
        let next_attempt_at = scylla_timestamp(next_attempt_at);
        let row = self.outbox_row(event_id).await?.ok_or_else(|| {
            EndpointStoreError::NotFound("device-token endpoint outbox event was not found".into())
        })?;
        let source = outbox_source(&row)?;
        let event = outbox_from_row(row)?;
        let retry_count = event.retry_count.checked_add(1).ok_or_else(|| {
            EndpointStoreError::Serialization("endpoint outbox retry count overflow".into())
        })?;
        let applied = self
            .apply_lwt(
                "UPDATE device_token_endpoint_aggregate SET status = ?, retry_count = ?, next_attempt_at = ?, lease_owner = null, lease_token = null, lease_expires_at = null, last_error = ?, due_at = ? \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? \
                 IF status = ? AND lease_owner = ? AND lease_token = ?",
                (
                    DeviceTokenEndpointOutboxStatus::Pending.as_str(),
                    i32::try_from(retry_count).map_err(|_| {
                        EndpointStoreError::Serialization("endpoint outbox retry count overflow".into())
                    })?,
                    next_attempt_at,
                    Self::bounded_error(error),
                    next_attempt_at,
                    source.tenant_id,
                    source.app_id,
                    source.token_type,
                    source.app_sandbox,
                    source.token_hash,
                    OUTBOX_ROW_KIND,
                    source.row_id,
                    DeviceTokenEndpointOutboxStatus::Leased.as_str(),
                    lease_owner,
                    lease_token,
                ),
            )
            .await?;
        if applied {
            self.move_due_locator(event_id, source.due_at, Some(next_attempt_at))
                .await?;
            Ok(())
        } else {
            Err(EndpointStoreError::NotFound(
                "leased device-token endpoint outbox event was not found".into(),
            ))
        }
    }

    /// Confirms delivery of a leased event.
    pub async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), EndpointStoreError> {
        self.init_schema().await?;
        let lease_token = Self::lease_token(lease_owner, lease_token)?;
        let row = self.outbox_row(event_id).await?.ok_or_else(|| {
            EndpointStoreError::NotFound("device-token endpoint outbox event was not found".into())
        })?;
        let source = outbox_source(&row)?;
        let applied = self
            .apply_lwt(
                "UPDATE device_token_endpoint_aggregate SET status = ?, lease_owner = null, lease_token = null, lease_expires_at = null, delivered_at = ?, due_at = null \
                 WHERE tenant_id = ? AND app_id = ? AND token_type = ? AND app_sandbox = ? AND token_hash = ? AND row_kind = ? AND row_id = ? \
                 IF status = ? AND lease_owner = ? AND lease_token = ?",
                (
                    DeviceTokenEndpointOutboxStatus::Delivered.as_str(),
                    scylla_timestamp(Utc::now()),
                    source.tenant_id,
                    source.app_id,
                    source.token_type,
                    source.app_sandbox,
                    source.token_hash,
                    OUTBOX_ROW_KIND,
                    source.row_id,
                    DeviceTokenEndpointOutboxStatus::Leased.as_str(),
                    lease_owner,
                    lease_token,
                ),
            )
            .await?;
        if applied {
            self.move_due_locator(event_id, source.due_at, None).await?;
            Ok(())
        } else {
            Err(EndpointStoreError::NotFound(
                "leased device-token endpoint outbox event was not found".into(),
            ))
        }
    }
}

fn encode_owner_snapshot(
    owners: &BTreeSet<DeviceTokenOwnerRelation>,
) -> Result<String, EndpointStoreError> {
    serde_json::to_string(
        &owners
            .iter()
            .map(|owner| [owner.user_id, owner.device_id])
            .collect::<Vec<_>>(),
    )
    .map_err(EndpointStoreError::from)
}

fn decode_owner_snapshot(
    encoded: &str,
) -> Result<BTreeSet<DeviceTokenOwnerRelation>, EndpointStoreError> {
    let values: Vec<[i64; 2]> = serde_json::from_str(encoded)?;
    let count = values.len();
    let owners = values
        .into_iter()
        .map(|[user_id, device_id]| DeviceTokenOwnerRelation { user_id, device_id })
        .collect::<BTreeSet<_>>();
    if owners.len() != count {
        return Err(EndpointStoreError::Serialization(
            "owner snapshot contains duplicate relations".into(),
        ));
    }
    if owners.is_empty() {
        return Err(EndpointStoreError::Serialization(
            "owner snapshot must not be empty".into(),
        ));
    }
    for owner in &owners {
        owner
            .validate()
            .map_err(EndpointStoreError::Serialization)?;
    }
    Ok(owners)
}

fn endpoint_from_row(row: AggregateRow) -> Result<DeviceTokenEndpoint, EndpointStoreError> {
    if row.row_kind != ENDPOINT_ROW_KIND || row.row_id != ENDPOINT_ROW_ID {
        return Err(EndpointStoreError::Serialization(
            "invalid Scylla endpoint row key".into(),
        ));
    }
    let key = DeviceTokenEndpointKey {
        tenant_id: row.tenant_id,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash,
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    let token_key_version =
        u32::try_from(row.token_key_version.ok_or_else(|| {
            EndpointStoreError::Serialization("missing token key version".into())
        })?)
        .map_err(|_| EndpointStoreError::Serialization("invalid token key version".into()))?;
    if token_key_version == 0 {
        return Err(EndpointStoreError::Serialization(
            "token key version must be positive".into(),
        ));
    }
    let secret_key_version = row
        .secret_key_version
        .map(u32::try_from)
        .transpose()
        .map_err(|_| EndpointStoreError::Serialization("invalid secret key version".into()))?;
    if secret_key_version == Some(0) {
        return Err(EndpointStoreError::Serialization(
            "secret key version must be positive".into(),
        ));
    }
    if row.encrypted_secret.is_some() != secret_key_version.is_some() {
        return Err(EndpointStoreError::Serialization(
            "encrypted secret and secret key version must agree".into(),
        ));
    }
    Ok(DeviceTokenEndpoint {
        key,
        encrypted_token: row
            .encrypted_token
            .ok_or_else(|| EndpointStoreError::Serialization("missing encrypted token".into()))?,
        token_key_version,
        encrypted_secret: row.encrypted_secret,
        secret_key_version,
        no_muted: row
            .no_muted
            .ok_or_else(|| EndpointStoreError::Serialization("missing no_muted".into()))?,
        owner_snapshot: decode_owner_snapshot(
            row.owner_snapshot.as_deref().ok_or_else(|| {
                EndpointStoreError::Serialization("missing owner snapshot".into())
            })?,
        )?,
        version: u64::try_from(
            row.version.ok_or_else(|| {
                EndpointStoreError::Serialization("missing endpoint version".into())
            })?,
        )
        .map_err(|_| EndpointStoreError::Serialization("invalid endpoint version".into()))?,
        created_at: row.created_at.ok_or_else(|| {
            EndpointStoreError::Serialization("missing endpoint created_at".into())
        })?,
        updated_at: row.updated_at.ok_or_else(|| {
            EndpointStoreError::Serialization("missing endpoint updated_at".into())
        })?,
    })
}

fn outbox_source(row: &AggregateRow) -> Result<OutboxSource, EndpointStoreError> {
    if row.row_kind != OUTBOX_ROW_KIND || row.row_id == ENDPOINT_ROW_ID {
        return Err(EndpointStoreError::Serialization(
            "invalid Scylla endpoint outbox row key".into(),
        ));
    }
    let key = DeviceTokenEndpointKey {
        tenant_id: row.tenant_id,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash.clone(),
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    row.due_shard.ok_or_else(|| {
        EndpointStoreError::Serialization("missing endpoint outbox due_shard".into())
    })?;
    Ok(OutboxSource {
        tenant_id: key.tenant_id,
        app_id: key.app_id,
        token_type: key.token_type,
        app_sandbox: key.app_sandbox,
        token_hash: key.token_hash,
        row_id: row.row_id,
        due_at: row.due_at.ok_or_else(|| {
            EndpointStoreError::Serialization("missing endpoint outbox due_at".into())
        })?,
    })
}

fn outbox_source_from_event(
    event: &DeviceTokenEndpointOutboxEntity,
    due_at: DateTime<Utc>,
) -> Result<OutboxSource, EndpointStoreError> {
    event
        .key
        .validate()
        .map_err(EndpointStoreError::Serialization)?;
    Ok(OutboxSource {
        tenant_id: event.key.tenant_id,
        app_id: event.key.app_id,
        token_type: event.key.token_type,
        app_sandbox: event.key.app_sandbox,
        token_hash: event.key.token_hash.clone(),
        row_id: event.event_id,
        due_at,
    })
}

fn outbox_from_row(
    row: AggregateRow,
) -> Result<DeviceTokenEndpointOutboxEntity, EndpointStoreError> {
    if row.row_kind != OUTBOX_ROW_KIND || row.row_id == ENDPOINT_ROW_ID {
        return Err(EndpointStoreError::Serialization(
            "invalid Scylla endpoint outbox row key".into(),
        ));
    }
    let key = DeviceTokenEndpointKey {
        tenant_id: row.tenant_id,
        app_id: row.app_id,
        token_type: row.token_type,
        app_sandbox: row.app_sandbox,
        token_hash: row.token_hash,
    };
    key.validate().map_err(EndpointStoreError::Serialization)?;
    let kind = match row
        .event_kind
        .ok_or_else(|| EndpointStoreError::Serialization("missing endpoint outbox kind".into()))?
        .as_str()
    {
        "registered" => DeviceTokenEndpointOutboxKind::Registered,
        "owner_set_replaced" => DeviceTokenEndpointOutboxKind::OwnerSetReplaced,
        "owner_removed" => DeviceTokenEndpointOutboxKind::OwnerRemoved,
        "endpoint_removed" => DeviceTokenEndpointOutboxKind::EndpointRemoved,
        "reencrypted" => DeviceTokenEndpointOutboxKind::Reencrypted,
        value => {
            return Err(EndpointStoreError::Serialization(format!(
                "unknown endpoint outbox kind: {value}"
            )))
        }
    };
    let event_id = row.event_id.ok_or_else(|| {
        EndpointStoreError::Serialization("missing endpoint outbox event_id".into())
    })?;
    let version = u64::try_from(row.event_version.ok_or_else(|| {
        EndpointStoreError::Serialization("missing endpoint outbox version".into())
    })?)
    .map_err(|_| EndpointStoreError::Serialization("invalid endpoint outbox version".into()))?;
    let created_at = row.event_created_at.ok_or_else(|| {
        EndpointStoreError::Serialization("missing endpoint outbox created_at".into())
    })?;
    let status = row
        .status
        .as_deref()
        .map(DeviceTokenEndpointOutboxStatus::parse)
        .transpose()?
        .unwrap_or(DeviceTokenEndpointOutboxStatus::Pending);
    let retry_count = row.retry_count.unwrap_or_default();
    if retry_count < 0 {
        return Err(EndpointStoreError::Serialization(
            "invalid endpoint outbox retry count".into(),
        ));
    }
    Ok(DeviceTokenEndpointOutboxEntity {
        event_id,
        key,
        version,
        kind,
        status,
        retry_count: u32::try_from(retry_count).map_err(|_| {
            EndpointStoreError::Serialization("invalid endpoint outbox retry count".into())
        })?,
        next_attempt_at: row.next_attempt_at.unwrap_or(created_at),
        lease_owner: row.lease_owner,
        lease_token: row.lease_token,
        lease_expires_at: row.lease_expires_at,
        last_error: row.last_error,
        created_at,
        delivered_at: row.delivered_at,
    })
}

fn outbox_kind_name(kind: DeviceTokenEndpointOutboxKind) -> &'static str {
    match kind {
        DeviceTokenEndpointOutboxKind::Registered => "registered",
        DeviceTokenEndpointOutboxKind::OwnerSetReplaced => "owner_set_replaced",
        DeviceTokenEndpointOutboxKind::OwnerRemoved => "owner_removed",
        DeviceTokenEndpointOutboxKind::EndpointRemoved => "endpoint_removed",
        DeviceTokenEndpointOutboxKind::Reencrypted => "reencrypted",
    }
}

fn query(error: impl std::fmt::Display) -> EndpointStoreError {
    EndpointStoreError::Query(error.to_string())
}

fn endpoint_matches_owner_scope(
    scope: &DeviceTokenEndpointOwnerScope,
    endpoint: &DeviceTokenEndpoint,
) -> bool {
    endpoint.key.tenant_id == scope.tenant_id
        && endpoint.key.app_id == scope.app_id
        && endpoint.owner_snapshot.contains(&scope.owner)
}

/// Build the unique tenant/app key-version scopes a mutation must reserve.
fn mutation_target_scopes(
    key: &DeviceTokenEndpointKey,
    token_key_version: u32,
    secret_key_version: Option<u32>,
) -> Vec<DeviceTokenEndpointKeyVersionScope> {
    let mut versions = BTreeSet::from([token_key_version]);
    if let Some(version) = secret_key_version {
        versions.insert(version);
    }
    versions
        .into_iter()
        .map(|key_version| DeviceTokenEndpointKeyVersionScope {
            tenant_id: key.tenant_id,
            app_id: key.app_id,
            key_version,
        })
        .collect()
}

#[cfg(feature = "push-tokens")]
#[async_trait::async_trait]
impl super::token_registration::DeviceTokenMutations for ScyllaDeviceTokenEndpoints {
    type Error = EndpointStoreError;

    /// Registers or updates one physical endpoint.
    async fn register(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        Self::register(self, request).await
    }

    /// Publishes a replacement binding in the authenticated device slot.
    async fn register_for_device(
        &self,
        request: RegisterDeviceTokenEndpoint,
    ) -> Result<DeviceTokenEndpoint, Self::Error> {
        Self::register_for_device(self, request).await
    }

    /// Returns the current endpoint for a complete scoped key.
    async fn find(
        &self,
        key: &DeviceTokenEndpointKey,
    ) -> Result<Option<DeviceTokenEndpoint>, Self::Error> {
        Self::find(self, key).await
    }

    /// Returns the endpoints for exactly one authenticated owner.
    async fn list_for_owner(
        &self,
        scope: &DeviceTokenEndpointOwnerScope,
    ) -> Result<Vec<DeviceTokenEndpoint>, Self::Error> {
        Self::list_for_owner(self, scope).await
    }

    /// Removes one owner under the snapshot and version fence.
    async fn unregister(
        &self,
        key: &DeviceTokenEndpointKey,
        caller: DeviceTokenOwnerRelation,
        owner_snapshot: BTreeSet<DeviceTokenOwnerRelation>,
        expected_version: Option<u64>,
    ) -> Result<bool, Self::Error> {
        Self::unregister(self, key, caller, owner_snapshot, expected_version).await
    }
}

#[cfg(feature = "push-tokens")]
#[async_trait::async_trait]
impl super::endpoint_outbox::DeviceTokenOutboxStore for ScyllaDeviceTokenEndpoints {
    /// Claims due invalidations across the ScyllaDB outbox shards.
    async fn claim_due(
        &self,
        lease_owner: &str,
        now: DateTime<Utc>,
        lease_duration: Duration,
        limit: usize,
    ) -> Result<Vec<DeviceTokenEndpointOutboxEntity>, Self::Error> {
        Self::claim_due(self, lease_owner, now, lease_duration, limit).await
    }

    /// Reschedules work while the dispatcher still holds its lease.
    async fn mark_delivery_failed(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
        error: &str,
        next_attempt_at: DateTime<Utc>,
    ) -> Result<(), Self::Error> {
        Self::mark_delivery_failed(
            self,
            event_id,
            lease_owner,
            lease_token,
            error,
            next_attempt_at,
        )
        .await
    }

    /// Acknowledges delivery using the current lease capability.
    async fn mark_delivered(
        &self,
        event_id: Uuid,
        lease_owner: &str,
        lease_token: &str,
    ) -> Result<(), Self::Error> {
        Self::mark_delivered(self, event_id, lease_owner, lease_token).await
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_owner_snapshot, encode_owner_snapshot, endpoint_matches_owner_scope};
    use crate::push::endpoint_contract::{
        DeviceTokenEndpoint, DeviceTokenEndpointKey, DeviceTokenEndpointKeyVersionScope,
        DeviceTokenEndpointOwnerScope, DeviceTokenOwnerRelation,
    };
    use chrono::Utc;
    use std::collections::BTreeSet;
    use uuid::Uuid;

    #[test]
    fn owner_snapshot_encoding_is_canonical_and_sorted() {
        let owners = BTreeSet::from([
            DeviceTokenOwnerRelation {
                user_id: 9,
                device_id: 2,
            },
            DeviceTokenOwnerRelation {
                user_id: 3,
                device_id: 8,
            },
        ]);

        let encoded = encode_owner_snapshot(&owners).expect("owner snapshot encoding");
        assert_eq!(encoded, "[[3,8],[9,2]]");
    }

    #[test]
    fn owner_snapshot_decoding_rejects_duplicate_relations() {
        assert!(decode_owner_snapshot("[[3,8],[3,8]]").is_err());
    }

    #[test]
    fn mutation_target_scopes_deduplicate_same_token_and_secret_version() {
        let key = DeviceTokenEndpointKey {
            tenant_id: Uuid::new_v4(),
            app_id: 3,
            token_type: 1,
            app_sandbox: false,
            token_hash: "scope-deduplication".into(),
        };

        assert_eq!(
            super::mutation_target_scopes(&key, 7, Some(7)),
            vec![DeviceTokenEndpointKeyVersionScope {
                tenant_id: key.tenant_id,
                app_id: key.app_id,
                key_version: 7,
            }]
        );
    }

    #[test]
    fn owner_lookup_filters_stale_and_cross_scope_endpoints() {
        let tenant_id = Uuid::new_v4();
        let owner = DeviceTokenOwnerRelation {
            user_id: 5,
            device_id: 8,
        };
        let scope = DeviceTokenEndpointOwnerScope {
            tenant_id,
            app_id: 3,
            owner,
        };
        let endpoint = |tenant_id, app_id, owner_snapshot| DeviceTokenEndpoint {
            key: DeviceTokenEndpointKey {
                tenant_id,
                app_id,
                token_type: 1,
                app_sandbox: false,
                token_hash: "owner-lookup".into(),
            },
            encrypted_token: vec![1],
            token_key_version: 7,
            encrypted_secret: None,
            secret_key_version: None,
            no_muted: false,
            owner_snapshot,
            version: 1,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        assert!(endpoint_matches_owner_scope(
            &scope,
            &endpoint(tenant_id, 3, BTreeSet::from([owner])),
        ));
        assert!(!endpoint_matches_owner_scope(
            &scope,
            &endpoint(
                tenant_id,
                3,
                BTreeSet::from([DeviceTokenOwnerRelation {
                    user_id: 6,
                    device_id: 8,
                }]),
            ),
        ));
        assert!(!endpoint_matches_owner_scope(
            &scope,
            &endpoint(Uuid::new_v4(), 3, BTreeSet::from([owner])),
        ));
    }
}
