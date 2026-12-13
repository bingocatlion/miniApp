//! Unary RPC methods exposed by the independent IM process.

use im_protocol::{
    protocol::{ApiMethodId, InitConnectionRequest},
    server::rpc::{RpcCancellationToken, RpcServer},
    ProtocolError, ProtocolResult, RpcContext,
};
use mp_im::envelope::rpc::PgPool;
use mp_im::protocol::{
    attachment_file::AttachmentFileHost,
    auth_scope::auth_session_scope_from_context,
    device_profile_postgres::PostgresDeviceProfileStore,
    dh_config::MessagesGetDhConfigHandler,
    file_access::register_direct_upload_handlers,
    file_multipart::register_multipart_handlers,
    file_transfer::{FileDownloadHandler, FileUploadHandler},
    init_connection::{
        device_profile_from_init_connection, production_nested_method_policies,
        InitConnectionHandler, InitConnectionProfileWriter, NESTED_QUERY_DEADLINE,
    },
    user_discovery::PostgresContactsSearchHandler,
    Wire2EnvelopeHost,
};
use mp_im::routing::{
    rate_limiter::RateLimiter,
    rpc_audit::{GatewayAuditLogger, TracingAuditSink},
    rpc_descriptor::{AuthPolicy, ImplementationStatus, MethodDescriptor},
    rpc_registry::{GatewayDispatchHandler, MethodRegistry},
    MethodMeta,
};
use std::{
    io,
    sync::{Arc, OnceLock},
};

use ApiMethodId::*;

const OWNER: &str = "standalone_im";
const METHODS: &[MethodDescriptor] = &[
    method(ApiInitconnection, "initConnection", true),
    method(ApiMessagesGetdhconfig, "messages.getDhConfig", false),
    method(ApiMessagesSettyping, "messages.setTyping", true),
    method(ApiUsersGetfulluser, "users.getFullUser", false),
    method(ApiContactsSearch, "contacts.search", false),
    method(ApiAccountRegisterdevice, "account.registerDevice", true),
    method(ApiAccountUnregisterdevice, "account.unregisterDevice", true),
    method(ApiMessagesSend, "messages.send", true),
    method(ApiMessagesCreatechat, "messages.createChat", true),
    method(ApiMessagesAddchatuser, "messages.addChatUser", true),
    method(ApiMessagesDeletechatuser, "messages.deleteChatUser", true),
    method(ApiMessagesEditchatadmin, "messages.editChatAdmin", true),
    method(ApiMessagesEditchattitle, "messages.editChatTitle", true),
    method(ApiMessagesEditchatabout, "messages.editChatAbout", true),
    method(ApiMessagesGetfullchat, "messages.getFullChat", false),
    method(ApiMessagesGetInbox, "messages.getInbox", false),
    method(ApiMessagesAckInbox, "messages.ackInbox", true),
    method(ApiMessagesGetdialogs, "messages.getDialogs", false),
    method(ApiMessagesToggledialogpin, "messages.toggleDialogPin", true),
    method(
        ApiMessagesMarkdialogunread,
        "messages.markDialogUnread",
        true,
    ),
    method(ApiMessagesGetpeerdialogs, "messages.getPeerDialogs", false),
    method(ApiMessagesGethistory, "messages.getHistory", false),
    method(ApiMessagesSearch, "messages.search", false),
    method(ApiMessagesReadhistory, "messages.readHistory", true),
    method(ApiUpdatesGetstate, "updates.getState", false),
    method(ApiUpdatesGetdifference, "updates.getDifference", false),
    method(ApiP2pPeerregister, "p2p.peerRegister", true),
    method(ApiP2pPeerlist, "p2p.peerList", false),
    method(ApiP2pPeergetendpoint, "p2p.peerGetEndpoint", false),
    method(ApiP2pPeerunregister, "p2p.peerUnregister", true),
    method(ApiP2pMailboxputbatch, "p2p.mailboxPutBatch", true),
    method(ApiP2pMailboxgetstate, "p2p.mailboxGetState", false),
    method(ApiP2pMailboxpull, "p2p.mailboxPull", false),
    method(ApiP2pMailboxackdelete, "p2p.mailboxAckDelete", true),
    method(ApiP2pMailboxclearexpired, "p2p.mailboxClearExpired", true),
    method(ApiP2pCallrequest, "p2p.callRequest", true),
    method(ApiP2pCallaccept, "p2p.callAccept", true),
    method(ApiP2pCallreject, "p2p.callReject", true),
    method(ApiP2pCallhangup, "p2p.callHangup", true),
    method(ApiP2pCallsendsignal, "p2p.callSendSignal", true),
    method(ApiP2pCallgetstate, "p2p.callGetState", false),
    method(ApiP2pCallgeticeservers, "p2p.callGetIceServers", false),
    method(ApiP2pCallpublishdevicekey, "p2p.callPublishDeviceKey", true),
    method(ApiP2pCallgetdevicekey, "p2p.callGetDeviceKey", false),
];
const DIRECT_UPLOAD_METHODS: &[MethodDescriptor] = &[
    method(ApiFilePresignedUpload, "file.presignedUpload", true),
    method(ApiFileConfirmUpload, "file.confirmUpload", true),
    method(
        ApiFilePresignedMultipartInit,
        "file.presignedMultipartInit",
        true,
    ),
    method(
        ApiFilePresignedMultipartRefresh,
        "file.presignedMultipartRefresh",
        true,
    ),
    method(ApiFileConfirmMultipart, "file.confirmMultipart", true),
];

/// Selects the active serving catalog for the configured storage capabilities.
fn method_catalog(
    attachments_enabled: bool,
    direct_upload_enabled: bool,
) -> &'static [MethodDescriptor] {
    static WITH_ATTACHMENTS: OnceLock<Vec<MethodDescriptor>> = OnceLock::new();
    static WITH_DIRECT_UPLOAD: OnceLock<Vec<MethodDescriptor>> = OnceLock::new();
    if !attachments_enabled {
        return METHODS;
    }
    let attachments = WITH_ATTACHMENTS.get_or_init(|| {
        METHODS
            .iter()
            .copied()
            .chain([
                method(ApiFileUpload, "file.upload", true),
                method(ApiFileDownload, "file.download", false),
                method(ApiFileMultipartInit, "file.multipartInit", true),
                method(ApiFileMultipartUploadPart, "file.multipartUploadPart", true),
                method(ApiFileMultipartComplete, "file.multipartComplete", true),
                method(ApiFileMultipartAbort, "file.multipartAbort", true),
            ])
            .collect()
    });
    if !direct_upload_enabled {
        return attachments;
    }
    WITH_DIRECT_UPLOAD.get_or_init(|| {
        attachments
            .iter()
            .chain(DIRECT_UPLOAD_METHODS)
            .copied()
            .collect()
    })
}

/// Declares an authenticated business method in the independent gateway catalog.
const fn method(id: ApiMethodId, wire_name: &'static str, mutating: bool) -> MethodDescriptor {
    MethodDescriptor {
        method_id: id as i32,
        wire_name,
        owner: OWNER,
        auth_policy: AuthPolicy::Authenticated,
        mutating,
        status: ImplementationStatus::Implemented,
    }
}

/// Installs the shared admission policy after business registration and before WSS listens.
pub(super) fn install(
    rpc: &mut RpcServer,
    limiter: Arc<RateLimiter>,
    pool: PgPool,
    hosts: &[Wire2EnvelopeHost],
    attachments: Option<Arc<AttachmentFileHost>>,
    direct_upload: bool,
) -> io::Result<()> {
    let descriptors = method_catalog(attachments.is_some(), direct_upload);
    if let Some(host) = attachments {
        rpc.register_handler(Box::new(FileUploadHandler::new(host.clone())));
        rpc.register_handler(Box::new(FileDownloadHandler::new(host.clone())));
        register_multipart_handlers(rpc, host.clone());
        if direct_upload {
            register_direct_upload_handlers(rpc, host);
        }
    }
    rpc.register_handler(Box::new(PostgresContactsSearchHandler::new(pool.clone())));
    let registered_hosts = hosts.to_vec();
    rpc.register_handler(Box::new(MessagesGetDhConfigHandler::new(
        move |context: &RpcContext| require_bootstrap_host(context, &registered_hosts),
    )));
    let (bootstrap, binding) = InitConnectionHandler::new_deferred(
        Arc::new(GatewayProfileWriter(PostgresDeviceProfileStore::new(pool))),
        production_nested_method_policies(),
        NESTED_QUERY_DEADLINE,
    );
    rpc.register_handler(Box::new(bootstrap));
    let mut audit = GatewayAuditLogger::new();
    audit.add_sink(Arc::new(TracingAuditSink));
    let mut registry = MethodRegistry::new(limiter, Arc::new(audit), descriptors);
    let mut methods = Vec::with_capacity(descriptors.len());
    for handler in rpc.take_unary_handlers() {
        let method_id = handler.method_id();
        let descriptor = descriptors
            .iter()
            .find(|descriptor| descriptor.method_id == method_id)
            .ok_or_else(|| {
                io::Error::other(format!("missing IM RPC descriptor for {method_id}"))
            })?;
        methods.push((method_id, handler.timeout()));
        registry.register_catalogued(
            OWNER,
            MethodMeta {
                method_id,
                name: descriptor.wire_name.to_owned(),
                mutating: descriptor.mutating,
                requires_auth: descriptor.requires_auth(),
                revoke_time_limit: None,
            },
            handler,
        );
    }
    registry.validate_manifest_factory_coverage();
    let registry = Arc::new(registry);
    InitConnectionHandler::bind_registry(&binding, &registry);
    tracing::debug!(
        methods = methods.len(),
        "Installed independent IM RPC policy"
    );
    for (id, timeout) in methods {
        rpc.register_handler(Box::new(GatewayDispatchHandler::new(
            id,
            registry.clone(),
            timeout,
        )));
    }
    Ok(())
}

/// Matches server-authenticated scope to a locally served host before decoding the DH query.
fn require_bootstrap_host(
    context: &RpcContext,
    hosts: &[Wire2EnvelopeHost],
) -> ProtocolResult<i64> {
    let scope = auth_session_scope_from_context(context)?;
    if !hosts
        .iter()
        .any(|host| host.app_id == scope.app_id && host.tenant_id == scope.tenant_id)
    {
        return Err(ProtocolError::AuthenticationFailed(
            "TENANT_APP_SCOPE_MISMATCH".to_string(),
        ));
    }
    Ok(scope.app_id)
}

/// Persists bootstrap metadata in the gateway's restricted pool.
struct GatewayProfileWriter(PostgresDeviceProfileStore);

#[async_trait::async_trait]
impl InitConnectionProfileWriter for GatewayProfileWriter {
    async fn write(
        &self,
        context: &RpcContext,
        request: &InitConnectionRequest,
        cancellation: RpcCancellationToken,
    ) -> ProtocolResult<()> {
        let profile = device_profile_from_init_connection(context, request, "backend", Vec::new())?;
        if cancellation.is_cancelled() {
            return Err(ProtocolError::RpcError {
                code: 408,
                message: "RPC_CANCELLED".to_string(),
            });
        }
        self.0.upsert(profile).await.map_err(|_| {
            tracing::warn!(
                request_id = context.request_id(),
                "device profile write failed"
            );
            ProtocolError::InternalError("device profile write failed".to_string())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serves a manual unread mark as an authenticated mutation, independently of read receipts.
    #[test]
    fn should_admit_manual_unread_as_an_authenticated_mutation() {
        let entries: Vec<_> = method_catalog(false, false)
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesMarkdialogunread as i32)
            .collect();
        assert_eq!(
            entries,
            [&method(
                ApiMessagesMarkdialogunread,
                "messages.markDialogUnread",
                true
            )]
        );
    }

    /// Exposes canonical conversation search only to authenticated sessions.
    #[test]
    fn should_admit_scoped_conversation_search_as_an_authenticated_read() {
        let entries: Vec<_> = method_catalog(false, false)
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesSearch as i32)
            .collect();
        assert_eq!(
            entries,
            [&method(ApiMessagesSearch, "messages.search", false)]
        );
    }

    /// Private dialog pins must be authenticated writes on the standalone listener.
    #[test]
    fn should_admit_private_dialog_pin_as_an_authenticated_mutation() {
        let entries: Vec<_> = method_catalog(false, false)
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesToggledialogpin as i32)
            .collect();
        assert_eq!(
            entries,
            [&method(
                ApiMessagesToggledialogpin,
                "messages.toggleDialogPin",
                true
            )]
        );
    }

    /// File transfer is authenticated and appears only in the storage-enabled serving catalog.
    #[test]
    fn should_admit_private_file_transfer_only_with_storage_enabled() {
        for (id, name, mutating) in [
            (ApiFileUpload, "file.upload", true),
            (ApiFileDownload, "file.download", false),
            (ApiFileMultipartInit, "file.multipartInit", true),
            (ApiFileMultipartUploadPart, "file.multipartUploadPart", true),
            (ApiFileMultipartComplete, "file.multipartComplete", true),
            (ApiFileMultipartAbort, "file.multipartAbort", true),
        ] {
            assert!(method_catalog(false, false)
                .iter()
                .all(|entry| entry.method_id != id as i32));
            let registered: Vec<_> = method_catalog(true, false)
                .iter()
                .filter(|entry| entry.method_id == id as i32)
                .collect();
            assert_eq!(registered.len(), 1, "{name}");
            assert_eq!(registered[0], &method(id, name, mutating));
        }
    }

    /// A private object store enables direct PUT only with the deployment's explicit flag.
    #[test]
    fn should_admit_direct_upload_only_when_explicitly_enabled() {
        for descriptor in DIRECT_UPLOAD_METHODS {
            for flags in [(false, false), (false, true), (true, false)] {
                assert!(method_catalog(flags.0, flags.1)
                    .iter()
                    .all(|entry| entry.method_id != descriptor.method_id));
            }
            assert_eq!(
                method_catalog(true, true)
                    .iter()
                    .filter(|entry| entry.method_id == descriptor.method_id)
                    .collect::<Vec<_>>(),
                [descriptor],
            );
        }
    }

    /// The independent gateway admits stable invitations only as authenticated writes.
    #[test]
    fn should_admit_stable_group_invitation_as_an_authenticated_mutation() {
        let entries: Vec<_> = METHODS
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesAddchatuser as i32)
            .collect();
        assert_eq!(
            entries.len(),
            1,
            "one serving invitation descriptor required"
        );
        let entry = entries[0];
        assert_eq!(entry.wire_name, "messages.addChatUser");
        assert_eq!(entry.owner, OWNER);
        assert_eq!(entry.auth_policy, AuthPolicy::Authenticated);
        assert!(entry.mutating);
        assert_eq!(entry.status, ImplementationStatus::Implemented);
    }

    /// The standalone gateway lists stable removal as one authenticated write.
    #[test]
    fn should_admit_stable_group_removal_as_an_authenticated_mutation() {
        let entries: Vec<_> = METHODS
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesDeletechatuser as i32)
            .collect();
        assert_eq!(entries.len(), 1, "one serving removal descriptor required");
        let entry = entries[0];
        assert_eq!(entry.wire_name, "messages.deleteChatUser");
        assert_eq!(entry.owner, OWNER);
        assert_eq!(entry.auth_policy, AuthPolicy::Authenticated);
        assert!(entry.mutating);
        assert_eq!(entry.status, ImplementationStatus::Implemented);
    }

    /// Role changes require the standalone gateway's authenticated write admission.
    #[test]
    fn should_admit_stable_group_role_changes_as_an_authenticated_mutation() {
        let entries: Vec<_> = METHODS
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesEditchatadmin as i32)
            .collect();
        assert_eq!(
            entries.len(),
            1,
            "one serving role change descriptor required"
        );
        let entry = entries[0];
        assert_eq!(entry.wire_name, "messages.editChatAdmin");
        assert_eq!(entry.owner, OWNER);
        assert_eq!(entry.auth_policy, AuthPolicy::Authenticated);
        assert!(entry.mutating);
        assert_eq!(entry.status, ImplementationStatus::Implemented);
    }

    /// Current group details require authentication but must not enter the mutation admission path.
    #[test]
    fn should_admit_current_group_details_as_a_unique_authenticated_read() {
        // given / when
        let entries: Vec<_> = METHODS
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesGetfullchat as i32)
            .collect();
        // then
        assert_eq!(
            entries.len(),
            1,
            "current group details require one serving descriptor"
        );
        let entry = entries[0];
        assert_eq!(entry.wire_name, "messages.getFullChat");
        assert_eq!(entry.owner, OWNER);
        assert_eq!(entry.auth_policy, AuthPolicy::Authenticated);
        assert!(!entry.mutating);
        assert_eq!(entry.status, ImplementationStatus::Implemented);
    }

    /// The serving mutation must keep authentication, quota/audit admission and a unique catalog identity.
    #[test]
    fn should_admit_stable_group_creation_as_an_authenticated_mutation_in_the_serving_catalog() {
        // given / when
        let descriptors: Vec<_> = METHODS
            .iter()
            .filter(|entry| entry.method_id == ApiMessagesCreatechat as i32)
            .collect();
        // then
        assert_eq!(
            descriptors.len(),
            1,
            "the serving group RPC needs exactly one admission descriptor"
        );
        let descriptor = descriptors[0];
        assert_eq!(descriptor.wire_name, "messages.createChat");
        assert_eq!(descriptor.owner, OWNER);
        assert_eq!(descriptor.auth_policy, AuthPolicy::Authenticated);
        assert!(descriptor.mutating);
        assert_eq!(descriptor.status, ImplementationStatus::Implemented);
    }
}
