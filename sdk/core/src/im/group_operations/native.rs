//! Native durable group operations, separate from message outbox rows and transport request IDs.

use super::creation::{confirmed_reference, creation_request};
use super::membership::{
    confirmed_membership, membership_request, GroupMembershipChange, MembershipKind,
};
use super::{GroupCreationStatus, GroupInvitationStatus, GroupRemovalStatus, GroupRoleStatus};
use crate::SdkError;
use crate::{
    group_channel_session::SessionRpcTransport, wire2_config::EnvelopeSyncScope, SdkResult,
};
use im_protocol::{
    protocol::{
        input_user, ApiMethodId, MessagesAddChatUserRequest, MessagesCreateChatRequest,
        MessagesDeleteChatUserRequest, MessagesEditChatAdminRequest,
    },
    wire2::control::MESSAGE_ENVELOPE_V2,
};
use prost::Message;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};
use uuid::Uuid;

#[cfg(feature = "updates")]
mod binding;
#[cfg(feature = "updates")]
mod dispatch;
mod schema;

const CREATE: i64 = 0;

/// Owns native records for one authenticated application/account/device scope.
pub struct NativeGroupOperations {
    db: Arc<parking_lot::Mutex<Connection>>,
    scope: EnvelopeSyncScope,
    scope_key: String,
    runtime: tokio::runtime::Handle,
    dispatch: tokio::sync::Mutex<()>,
    #[cfg(feature = "updates")]
    binding: Option<Arc<binding::NativeAppBinding>>,
    #[cfg(feature = "updates")]
    wake: tokio::sync::Notify,
}

impl NativeGroupOperations {
    /// Opens the account store; hosts invoke this constructor on their storage executor.
    pub fn open(
        path: &Path,
        scope: EnvelopeSyncScope,
        runtime: tokio::runtime::Handle,
    ) -> SdkResult<Self> {
        scope.validate(scope.app_id)?;
        scope.account_user_id().ok_or_else(|| {
            SdkError::AuthenticationError("invalid group operation account".into())
        })?;
        if !path.is_absolute() {
            return Err(SdkError::InvalidInput(
                "group operation storage requires an absolute path".into(),
            ));
        }
        match path.symlink_metadata() {
            Ok(metadata) if !metadata.is_file() || metadata.file_type().is_symlink() => {
                return Err(unavailable())
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(unavailable()),
            _ => {}
        }
        let mut db = Connection::open(path).map_err(storage_error)?;
        db.execute_batch("PRAGMA journal_mode=WAL;")
            .map_err(storage_error)?;
        schema::migrate(&mut db)?;
        let mut digest = Sha256::new();
        digest.update(scope.app_id.to_be_bytes());
        for part in [&scope.account_ref, &scope.device_ref] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
        Ok(Self {
            db: Arc::new(parking_lot::Mutex::new(db)),
            scope,
            scope_key: hex::encode(digest.finalize()),
            runtime,
            dispatch: tokio::sync::Mutex::new(()),
            #[cfg(feature = "updates")]
            binding: None,
            #[cfg(feature = "updates")]
            wake: tokio::sync::Notify::new(),
        })
    }

    /// Opens app-owned records under the same gate and original lease as the message outbox.
    #[cfg(feature = "updates")]
    pub(in crate::im) fn open_app(
        path: &Path,
        scope: EnvelopeSyncScope,
        runtime: tokio::runtime::Handle,
        app_files: Arc<tokio::sync::Mutex<()>>,
        lease: crate::im::app_runtime::ImLease,
    ) -> SdkResult<Self> {
        let binding = Arc::new(binding::NativeAppBinding::new(app_files, lease));
        binding.check()?;
        let mut store = Self::open(path, scope, runtime)?;
        binding.check()?;
        store.binding = Some(binding);
        Ok(store)
    }
    /// Persists an immutable stable operation before any network attempt.
    pub async fn queue(&self, operation: Uuid, title: &str, users: &[i64]) -> SdkResult<()> {
        let request = creation_request(&self.scope, operation, title, users)?.encode_to_vec();
        self.queue_request(operation, CREATE, request).await
    }

    /// Persists a stable invitation for offline replay.
    pub async fn queue_invitation(
        &self,
        operation: Uuid,
        group: i64,
        target: i64,
    ) -> SdkResult<()> {
        let (_, request) = membership_request(
            &self.scope,
            operation,
            group,
            target,
            GroupMembershipChange::Invite,
        )?;
        self.queue_request(operation, MembershipKind::Invitation as i64, request)
            .await
    }

    /// Persists a stable removal for offline replay.
    pub async fn queue_removal(&self, operation: Uuid, group: i64, target: i64) -> SdkResult<()> {
        let (_, request) = membership_request(
            &self.scope,
            operation,
            group,
            target,
            GroupMembershipChange::Remove,
        )?;
        self.queue_request(operation, MembershipKind::Removal as i64, request)
            .await
    }

    /// Reads the original stable removal outcome.
    pub async fn removal_status(&self, operation: Uuid) -> SdkResult<Option<GroupRemovalStatus>> {
        self.membership_status(operation, MembershipKind::Removal)
            .await
    }

    /// Persists a stable administrator role change for offline replay.
    pub async fn queue_role_change(
        &self,
        operation: Uuid,
        group: i64,
        target: i64,
        is_admin: bool,
    ) -> SdkResult<()> {
        let (_, request) = membership_request(
            &self.scope,
            operation,
            group,
            target,
            GroupMembershipChange::SetAdmin(is_admin),
        )?;
        self.queue_request(operation, MembershipKind::RoleChange as i64, request)
            .await
    }

    /// Reads the original stable role change outcome.
    pub async fn role_status(&self, operation: Uuid) -> SdkResult<Option<GroupRoleStatus>> {
        self.membership_status(operation, MembershipKind::RoleChange)
            .await
    }

    /// Stores the exact request once in the shared FIFO under the account and operation key.
    async fn queue_request(&self, operation: Uuid, kind: i64, request: Vec<u8>) -> SdkResult<()> {
        let scope = self.scope_key.clone();
        self.with_connection(move |db| {
            let operation = operation.to_string();
            let inserted = db.execute(
                "INSERT INTO im_group_operations(scope,operation_id,request,kind) VALUES (?1,?2,?3,?4)
                 ON CONFLICT(scope,operation_id) DO NOTHING",
                params![scope, operation, request, kind],
            ).map_err(storage_error)?;
            if inserted == 0 {
                let (stored_kind, stored): (i64, Vec<u8>) = db.query_row(
                    "SELECT kind,request FROM im_group_operations WHERE scope=?1 AND operation_id=?2",
                    params![scope, operation],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                ).map_err(storage_error)?;
                if stored_kind != kind || stored != request {
                    let message = if kind == CREATE { "GROUP_CREATE_REQUEST_CONFLICT" } else { "GROUP_MEMBER_REQUEST_CONFLICT" };
                    return Err(SdkError::api_failure(409, message.into()));
                }
            }
            Ok(())
        }).await?;
        tracing::debug!(kind, "persisted stable group operation");
        #[cfg(feature = "updates")]
        self.wake.notify_one();
        Ok(())
    }

    /// Reads the retained original invitation outcome without fetching the live roster.
    pub async fn invitation_status(
        &self,
        operation: Uuid,
    ) -> SdkResult<Option<GroupInvitationStatus>> {
        self.membership_status(operation, MembershipKind::Invitation)
            .await
    }

    /// Reads only the requested type of membership operation for the current account.
    async fn membership_status(
        &self,
        operation: Uuid,
        kind: MembershipKind,
    ) -> SdkResult<Option<GroupInvitationStatus>> {
        let scope = self.scope_key.clone();
        let app = self.scope.app_id;
        self.with_connection(move |db| {
            let operation = operation.to_string();
            let row = db.query_row(
                "SELECT request,result,rejection FROM im_group_operations WHERE scope=?1 AND operation_id=?2 AND kind=?3",
                params![scope, operation, kind as i64],
                |row| Ok((row.get::<_,Vec<u8>>(0)?,row.get::<_,Option<Vec<u8>>>(1)?,row.get::<_,Option<i32>>(2)?)),
            ).optional().map_err(storage_error)?;
            row.map(|(request,result,rejection)| match (result,rejection) {
                (None,None) => Ok(GroupInvitationStatus::Queued),
                (Some(response),None) => {
                    let group = membership_group(kind, &request, &operation, app)?;
                    confirmed_membership(kind, &response, group)
                }
                (None,Some(code)) => Ok(GroupInvitationStatus::Rejected { code }),
                _ => Err(unavailable()),
            }).transpose()
        }).await
    }

    /// Reads a retained local outcome without requiring an online connection.
    pub async fn status(&self, operation: Uuid) -> SdkResult<Option<GroupCreationStatus>> {
        let scope = self.scope_key.clone();
        self.with_connection(move|db| {
            let row:Option<(Option<Vec<u8>>,Option<i32>)>=db.query_row("SELECT result,rejection FROM im_group_operations WHERE scope=?1 AND operation_id=?2 AND kind=0",params![scope,operation.to_string()],|row|Ok((row.get(0)?,row.get(1)?))).optional().map_err(storage_error)?;
            row.map(|row|match row {
                (None,None)=>Ok(GroupCreationStatus::Queued),
                (Some(result),None)=>Ok(GroupCreationStatus::Created(confirmed_reference(&result)?)),
                (None,Some(code))=>Ok(GroupCreationStatus::Rejected {code}),
                _=>Err(unavailable()),
            }).transpose()
        }).await
    }
    /// Attempts one pending operation on the verified matching transport and persists a final outcome.
    pub async fn dispatch_next(&self, transport: &dyn SessionRpcTransport) -> SdkResult<bool> {
        let _turn = self.dispatch.lock().await;
        self.require_transport_scope(transport)?;
        let scope = self.scope_key.clone();
        let next=self.with_connection(move|db| {
            db.query_row("SELECT operation_id,request,kind FROM im_group_operations WHERE scope=?1 AND result IS NULL AND rejection IS NULL ORDER BY enqueue_order LIMIT 1",[scope],|row|Ok((row.get::<_,String>(0)?,row.get::<_,Vec<u8>>(1)?,row.get::<_,i64>(2)?))).optional().map_err(storage_error)
        }).await?;
        let Some((operation, request, kind)) = next else {
            return Ok(false);
        };
        let (method, membership) = if kind == CREATE {
            if MessagesCreateChatRequest::decode(request.as_slice())
                .map_err(|_| unavailable())?
                .operation_id
                .as_deref()
                != Some(operation.as_str())
            {
                return Err(unavailable());
            }
            (ApiMethodId::ApiMessagesCreatechat, None)
        } else {
            let (kind, method) = MembershipKind::dispatch(kind).ok_or_else(unavailable)?;
            let group = membership_group(kind, &request, &operation, self.scope.app_id)?;
            (method, Some((kind, group)))
        };
        self.require_transport_scope(transport)?;
        let outcome = transport.call_with_response(method as i32, request).await;
        self.require_transport_scope(transport)?;
        let (response, rejection) = match outcome {
            Ok(response) => {
                if let Some((kind, group)) = membership {
                    confirmed_membership(kind, &response, group)?;
                } else {
                    confirmed_reference(&response)?;
                }
                (Some(response), None)
            }
            Err(crate::SdkError {
                diagnostic:
                    crate::SdkErrorKind::Api {
                        code: code @ (400 | 403 | 404 | 409 | 413 | 422 | 501),
                        ..
                    },
                ..
            }) => (None, Some(code)),
            Err(error) => return Err(error.into()),
        };
        let scope = self.scope_key.clone();
        self.with_connection(move|db| {
            db.execute("UPDATE im_group_operations SET result=?3,rejection=?4 WHERE scope=?1 AND operation_id=?2 AND result IS NULL AND rejection IS NULL",params![scope,operation,response,rejection]).map_err(storage_error)?;
            Ok(())
        }).await?;
        tracing::debug!(rejection, "retained stable group operation outcome");
        Ok(true)
    }

    /// Replays group operations alongside private sends on the account's local executor.
    #[cfg(feature = "updates")]
    pub(in crate::im) async fn drive(&self, runtime: &crate::im::adapter::ProtocolClientRuntime) {
        let transport =
            crate::group_channel_session::ProtocolClientRpcTransport::from_runtime(runtime);
        dispatch::drive(&self.wake, || async {
            let result = self.dispatch_next(&transport).await;
            if matches!(
                result,
                Err(SdkError {
                    diagnostic: crate::SdkErrorKind::Api { code: 428, .. },
                    ..
                })
            ) {
                runtime.schedule_account_catch_up();
            }
            result
        })
        .await;
    }

    /// Rechecks the live binding after waits, before old account bytes can reach a changed connection.
    fn require_transport_scope(&self, transport: &dyn SessionRpcTransport) -> SdkResult<()> {
        #[cfg(feature = "updates")]
        if let Some(binding) = &self.binding {
            binding.check()?;
        }
        if !transport.has_negotiated_capability(MESSAGE_ENVELOPE_V2)
            || transport.envelope_sync_scope().as_ref() != Some(&self.scope)
        {
            return Err(SdkError::AuthenticationError(
                "group operation transport scope changed".into(),
            ));
        }
        Ok(())
    }

    /// Executes SQLite operations off the account's connection executor.
    async fn with_connection<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Connection) -> SdkResult<T> + Send + 'static,
    ) -> SdkResult<T> {
        #[cfg(feature = "updates")]
        let binding = self.binding.clone();
        #[cfg(feature = "updates")]
        let turn = match &binding {
            Some(binding) => Some(binding.lock().await?),
            None => None,
        };
        let db = self.db.clone();
        self.runtime
            .spawn_blocking(move || {
                #[cfg(feature = "updates")]
                let _turn = turn;
                #[cfg(feature = "updates")]
                if let Some(binding) = &binding {
                    binding.check()?;
                }
                operation(&db.lock())
            })
            .await
            .map_err(|_| unavailable())?
    }
}

/// Confirms that stored membership bytes retain the original operation and application.
fn membership_group(
    kind: MembershipKind,
    bytes: &[u8],
    operation: &str,
    app: i64,
) -> SdkResult<i64> {
    let (group, target, request_operation) = match kind {
        MembershipKind::Invitation => {
            let request = MessagesAddChatUserRequest::decode(bytes).map_err(|_| unavailable())?;
            if request.fwd_limit != 0 {
                return Err(unavailable());
            }
            (request.chat_id, request.user_id, request.operation_id)
        }
        MembershipKind::Removal => {
            let request =
                MessagesDeleteChatUserRequest::decode(bytes).map_err(|_| unavailable())?;
            if request.revoke_history == Some(true) {
                return Err(unavailable());
            }
            (request.chat_id, request.user_id, request.operation_id)
        }
        MembershipKind::RoleChange => {
            let request = MessagesEditChatAdminRequest::decode(bytes).map_err(|_| unavailable())?;
            (request.chat_id, request.user_id, request.operation_id)
        }
    };
    if request_operation.as_deref() != Some(operation)
        || group <= 0
        || !matches!(target.and_then(|value| value.kind),
            Some(input_user::Kind::InputUser(user)) if user.user_id > 0 && user.app_id == Some(app) && user.access_hash == 0)
    {
        return Err(unavailable());
    }
    Ok(group)
}

/// Records only the SQLite error category rather than paths, titles, identities or request bytes.
fn storage_error(error: rusqlite::Error) -> SdkError {
    tracing::debug!(sqlite_code=?error.sqlite_error_code(),"group operation storage failure");
    unavailable()
}

/// Bounds native storage failure messages.
fn unavailable() -> SdkError {
    SdkError::StorageError("group operation storage unavailable".into())
}
