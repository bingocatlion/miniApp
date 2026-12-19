//! Loopback acceptance probe for durable group operations on the real Auth/WSS gateway.
//! Credentials enter on bounded stdin; stdout contains only a public test receipt.

/// Runs the native acceptance probe.
#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run()
}

/// This probe is a native executable and never builds the browser bundle.
#[cfg(target_arch = "wasm32")]
fn main() {
    panic!("group_operations_native requires a native target")
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use anyhow::{anyhow, ensure, Context, Result};
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    use ed25519_dalek::{Signer, SigningKey};
    use im_protocol::protocol::{
        message_content, message_envelope, ApiMethodId, ConversationKind, ConversationRef,
        FileDownloadRequest, FileMultipartInitRequest, FileMultipartUploadPartRequest,
        FilePresignedUploadResponse, FileRef, FileUploadRequest, MediaContent, MediaType,
        MessageContent, MessageEnvelope, MessagesCreateChatResponse, MessagesGetDialogsRequest,
        MessagesGetDialogsResponse, MessagesGetHistoryRequest, MessagesSendRequest, TextContent,
        UpdatesGetStateRequest, UpdatesGetStateResponse,
    };
    use mp_sdk_core::{
        errors::{Result as RpcResult, SdkError as RpcError},
        group_channel_session::{AccountSession, ProtocolClientRpcTransport, SessionRpcTransport},
        im::{
            adapter::{FileProtocolRuntime, ProtocolClientRuntime},
            credentials::{ImCredentialProvider, ImDeviceSigner},
            group_operations::{GroupCreationStatus, GroupInvitationStatus, NativeGroupOperations},
            group_view::{fetch_current_group, GroupMemberRole},
            outbox::{AppOutboxStatus, NativeImOutbox},
        },
        sdk_api::SdkApi,
        updates::{
            native_storage::RusqliteUpdatesStorage,
            storage::UpdatesStorage,
            types::{EnvelopeDialogRecord, LocalUpdatesState},
            SdkUpdate, UpdateListener, UpdatesConfig,
        },
        wire2_config::EnvelopeSyncScope,
        FileProtocolClient, SdkError, SdkErrorKind,
    };
    use prost::Message;
    use serde::Deserialize;
    use sha2::{Digest, Sha256};
    use std::{
        io::{self, Read},
        path::PathBuf,
        process::ExitCode,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Mutex,
        },
        time::Duration,
    };
    use url::Url;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        auth_proxy: String,
        gateway: Url,
        app_ref: String,
        operation: Uuid,
        storage_root: PathBuf,
        identities: Vec<Identity>,
        read_group: Option<String>,
        cold_device: Option<Identity>,
        legacy_device: Option<Identity>,
        #[serde(default)]
        verify_history: bool,
        #[serde(default)]
        verify_group_replies: bool,
        #[serde(default)]
        verify_attachment: bool,
        #[serde(default)]
        verify_direct_multipart: bool,
        #[serde(default)]
        verify_typing: bool,
        #[serde(default)]
        verify_group_typing: bool,
        group_typing_relay: Option<GroupTypingRelay>,
        #[serde(default)]
        verify_dialog_pin: bool,
        #[serde(default)]
        verify_group_dialog_pin: bool,
        group_pin_cold_device: Option<Identity>,
        #[serde(default)]
        verify_message_search: bool,
        #[serde(default)]
        verify_dialog_unread: bool,
        #[serde(default)]
        verify_forward: bool,
        #[serde(default)]
        verify_text_edit: bool,
        #[serde(default)]
        verify_retraction: bool,
        #[serde(default)]
        verify_reactions: bool,
        #[serde(default)]
        verify_membership_actions: bool,
        #[serde(default)]
        verify_group_info: bool,
        direct_storage_origin: Option<Url>,
        direct_browser_upload: Option<Url>,
        receiving_media: Option<Vec<ReceivingMediaFixture>>,
        #[serde(default)]
        verify_media_access_changes: bool,
    }

    #[derive(Deserialize)]
    struct GroupTypingRelay {
        auth_proxy: String,
        gateway: Url,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ReceivingMediaFixture {
        kind: String,
        filename: String,
        mime_type: String,
        bytes: String,
    }

    struct MediaReadback {
        file_id: String,
        size: i64,
        mime_type: String,
        digest: String,
    }

    impl MediaReadback {
        /// Verifies readable bytes against the content originally uploaded by the sender.
        async fn verify(&self, file: &FileProtocolClient) -> Result<()> {
            let bytes = file
                .download_attachment(&self.file_id, self.size, &self.mime_type)
                .await?;
            ensure!(
                hex::encode(Sha256::digest(&bytes)) == self.digest,
                "attachment digest changed"
            );
            Ok(())
        }

        /// Requires the scoped file RPC to reject an existing group attachment after access changes.
        async fn verify_unavailable(&self, file: &FileProtocolClient) -> Result<()> {
            ensure!(
                matches!(file.download_attachment(&self.file_id, self.size, &self.mime_type).await,
                Err(RpcError { diagnostic: SdkErrorKind::Api { code: 404, ref message, .. }, .. }) if message.contains("ATTACHMENT_NOT_AVAILABLE")),
                "file RPC did not confirm that the attachment was unavailable"
            );
            Ok(())
        }
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Identity {
        device_session: String,
        signing_seed: String,
        noise_key: String,
    }

    struct DeviceProof(SigningKey);

    #[async_trait::async_trait]
    impl ImDeviceSigner for DeviceProof {
        /// Signs credential proof with this synthetic account's enrolled Ed25519 key.
        async fn sign(&self, input: &[u8]) -> RpcResult<[u8; 64]> {
            Ok(self.0.sign(input).to_bytes())
        }
    }

    struct Link {
        runtime: ProtocolClientRuntime,
        transport: Arc<ProtocolClientRpcTransport>,
        scope: EnvelopeSyncScope,
        updates: SdkApi,
        storage: Arc<RusqliteUpdatesStorage>,
        _renewals: tokio::sync::watch::Receiver<Option<i64>>,
    }

    /// Formats only SDK error codes rather than credentials or upstream response bodies.
    fn stage<E: Into<SdkError>>(name: &str) -> impl FnOnce(E) -> anyhow::Error + '_ {
        move |error| anyhow!("{name} failed (SDK {})", error.into().error_code())
    }

    /// Decodes a bounded fixture key without echoing input.
    fn key(value: &str) -> Result<Zeroizing<[u8; 32]>> {
        let mut result = Zeroizing::new([0; 32]);
        hex::decode_to_slice(value, &mut *result).map_err(|_| anyhow!("invalid fixture key"))?;
        Ok(result)
    }

    /// Connects through the real credential exchange and establishes both durable sync baselines.
    async fn connect(input: &Input, identity: &Identity) -> Result<Link> {
        connect_with_checkpoint(input, identity, false).await
    }

    /// Establishes an authenticated link, optionally using a recorded private-only baseline.
    async fn connect_with_checkpoint(
        input: &Input,
        identity: &Identity,
        legacy: bool,
    ) -> Result<Link> {
        connect_to(input, identity, legacy, &input.auth_proxy, &input.gateway).await
    }

    /// Connects a fixture identity through the designated loopback serving node.
    async fn connect_to(
        input: &Input,
        identity: &Identity,
        legacy: bool,
        auth_proxy: &str,
        gateway: &Url,
    ) -> Result<Link> {
        let signer = DeviceProof(SigningKey::from_bytes(&*key(&identity.signing_seed)?));
        let provider = ImCredentialProvider::new(auth_proxy)
            .map_err(stage("credential provider"))?
            .with_expected_gateway(gateway.clone())
            .map_err(stage("gateway pin"))?;
        let (runtime, renewals) = provider
            .connect(
                &input.app_ref,
                identity.device_session.clone(),
                None,
                *key(&identity.noise_key)?,
                signer,
            )
            .await
            .map_err(stage("authenticated Wire2"))?;
        let transport = Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime));
        let scope = transport
            .envelope_sync_scope()
            .context("verified scope missing")?;
        let user = scope.account_user_id().context("verified user missing")?;
        let device = hex::encode(Sha256::digest(scope.device_ref.as_bytes()));
        let cache = input
            .storage_root
            .join(format!("updates-{user}-{device}.sqlite"));
        let storage = Arc::new(
            RusqliteUpdatesStorage::open_with_app_id(
                cache.to_str().context("invalid storage path")?,
                scope.app_id,
            )
            .map_err(stage("updates store"))?,
        );
        if legacy {
            seed_legacy_checkpoint(transport.as_ref(), storage.as_ref(), &scope).await?;
        }
        let updates = SdkApi::with_updates_runtime(
            storage.clone(),
            transport.clone(),
            &UpdatesConfig {
                current_user_id: Some(user),
                ..Default::default()
            },
        )
        .with_app_id(scope.app_id);
        updates
            .trigger_updates_sync_once()
            .await
            .map_err(stage("initial difference"))?;
        Ok(Link {
            runtime,
            transport,
            scope,
            updates,
            storage,
            _renewals: renewals,
        })
    }

    /// Records the actual private-only first page and the account position used by older SDKs.
    async fn seed_legacy_checkpoint(
        transport: &dyn SessionRpcTransport,
        storage: &dyn UpdatesStorage,
        scope: &EnvelopeSyncScope,
    ) -> Result<()> {
        let baseline = transport
            .call_with_response(
                ApiMethodId::ApiUpdatesGetstate as i32,
                UpdatesGetStateRequest {}.encode_to_vec(),
            )
            .await
            .map_err(stage("legacy baseline"))?;
        let state = UpdatesGetStateResponse::decode(baseline.as_slice())?
            .sync_state
            .context("missing legacy sync position")?;
        let legacy_page = transport
            .call_with_response(
                ApiMethodId::ApiMessagesGetdialogs as i32,
                MessagesGetDialogsRequest {
                    limit: 20,
                    ..Default::default()
                }
                .encode_to_vec(),
            )
            .await
            .map_err(stage("legacy dialog page"))?;
        let legacy_page = MessagesGetDialogsResponse::decode(legacy_page.as_slice())?;
        ensure!(
            legacy_page.items.is_empty()
                && !legacy_page.has_more
                && legacy_page.next_cursor.is_empty(),
            "expected an empty private-only dialog snapshot"
        );
        storage
            .save_envelope_sync_state(
                scope,
                &LocalUpdatesState {
                    app_id: scope.app_id,
                    pts: state.pts,
                    qts: state.qts,
                    date: state.date,
                    seq: state.seq,
                },
            )
            .await
            .map_err(stage("persist legacy baseline"))?;
        storage
            .save_envelope_dialog_record(scope, 0, &EnvelopeDialogRecord::default())
            .await
            .map_err(stage("persist legacy dialog checkpoint"))
    }

    struct ObserveReceipt {
        inner: Arc<ProtocolClientRpcTransport>,
        drop_next: AtomicBool,
        receipts: Arc<Mutex<Vec<(i64, bool)>>>,
        path: PathBuf,
        operation: Uuid,
    }

    #[async_trait::async_trait(?Send)]
    impl SessionRpcTransport for ObserveReceipt {
        /// Delegates capability selection to the real negotiated channel.
        fn has_negotiated_capability(&self, name: &str) -> bool {
            self.inner.has_negotiated_capability(name)
        }
        /// Delegates identity to the real authenticated channel.
        fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
            self.inner.envelope_sync_scope()
        }
        /// Keeps the transport contract complete; durable creation uses the awaited path.
        async fn call(&self, method: i32, payload: Vec<u8>) -> RpcResult<i64> {
            self.inner.call(method, payload).await
        }
        /// Drops one actual committed ACK at the RPC/storage boundary, leaving the server unchanged.
        async fn call_with_response(&self, method: i32, payload: Vec<u8>) -> RpcResult<Vec<u8>> {
            if method != ApiMethodId::ApiMessagesCreatechat as i32 {
                return Err(RpcError::InternalError("unexpected probe RPC".into()));
            }
            let db = rusqlite::Connection::open(&self.path)
                .map_err(|_| RpcError::StorageError("probe store unavailable".into()))?;
            let persisted: Vec<u8> = db
                .query_row(
                    "SELECT request FROM im_group_operations WHERE operation_id=?1",
                    [self.operation.to_string()],
                    |row| row.get(0),
                )
                .map_err(|_| RpcError::StorageError("probe record unavailable".into()))?;
            if persisted != payload {
                return Err(RpcError::StorageError(
                    "request did not match durable record".into(),
                ));
            }
            drop(db);
            let response = self.inner.call_with_response(method, payload).await?;
            let receipt = MessagesCreateChatResponse::decode(response.as_slice())
                .map_err(|_| RpcError::Serialization("invalid probe receipt".into()))?;
            let group = receipt
                .conversation
                .ok_or_else(|| RpcError::Serialization("missing group reference".into()))?;
            let replayed = receipt
                .replayed
                .ok_or_else(|| RpcError::Serialization("missing replay marker".into()))?;
            self.receipts
                .lock()
                .map_err(|_| RpcError::InternalError("probe receipt lock unavailable".into()))?
                .push((group.id, replayed));
            if self.drop_next.swap(false, Ordering::SeqCst) {
                Err(RpcError::Network(
                    "fixture dropped committed ACK before persistence".into(),
                ))
            } else {
                Ok(response)
            }
        }
    }

    /// Opens the native operation file on its storage executor.
    async fn open(path: PathBuf, scope: EnvelopeSyncScope) -> Result<NativeGroupOperations> {
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || NativeGroupOperations::open(&path, scope, handle))
            .await
            .context("storage executor failed")?
            .map_err(stage("group store"))
    }

    /// Serializes only public, current SDK projections; a removed caller stays a 404 error.
    async fn current_views(links: &[Link], group_id: i64) -> Result<Vec<serde_json::Value>> {
        let mut views = vec![];
        for link in links {
            let user_id = link
                .scope
                .account_user_id()
                .context("verified user missing")?
                .to_string();
            let view = match fetch_current_group(link.transport.as_ref(), group_id).await {
                Ok(view) => view,
                Err(SdkError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                }) => {
                    views.push(serde_json::json!({"user_id":user_id,"error":404}));
                    continue;
                }
                Err(error) => return Err(stage("authorized current group")(error)),
            };
            let role = |value| match value {
                GroupMemberRole::Creator => "creator",
                GroupMemberRole::Admin => "admin",
                GroupMemberRole::Member => "member",
            };
            let roster: Vec<_> = view
                .members
                .iter()
                .map(|member| {
                    serde_json::json!({
                        "user_id":member.user_id.to_string(),"role":role(member.role),
                        "inviter_id":member.inviter_id.map(|id|id.to_string()),
                        "joined_at_seconds":member.joined_at_seconds.map(|time|time.to_string()),
                    })
                })
                .collect();
            views.push(serde_json::json!({
                "user_id":user_id,"group_id":view.conversation.id.to_string(),"app_id":view.app_id.to_string(),
                "title":view.title,"about":view.about,"revision":view.revision.to_string(),
                "member_revision":view.member_revision.to_string(),"members":view.members.len(),
                "self_role":role(view.self_role),"roster":roster,
                "admin_rights":view.admin_rights.map(|rights|serde_json::json!({
                    "change_info":rights.change_info,"invite_users":rights.invite_users,
                })),
            }));
        }
        Ok(views)
    }

    struct TypingProbe {
        sender_id: i64,
        group_id: Option<i64>,
        delivery: tokio::sync::mpsc::UnboundedSender<bool>,
    }

    impl UpdateListener for TypingProbe {
        /// Captures only the expected conversation and author's complete typing event.
        fn on_update(&self, update: SdkUpdate) {
            if let SdkUpdate::UserTyping {
                peer_type,
                peer_id,
                user_id,
                is_typing: Some(active),
            } = update
            {
                let expected = self.group_id.map_or((1, self.sender_id), |id| (2, id));
                if (peer_type, peer_id) == expected && user_id == self.sender_id {
                    let _ = self.delivery.send(active);
                }
            }
        }
    }

    /// Reads the durable account positions to compare across fixture RPCs.
    async fn account_positions(session: &AccountSession) -> Result<(i64, i64, i64)> {
        let state = session
            .updates_get_state()
            .await
            .map_err(stage("account positions"))?
            .sync_state
            .context("missing account baseline")?;
        Ok((state.pts, state.qts, state.seq))
    }

    /// Confirms typing and cancellation through actual Auth, WSS and SDK listeners.
    async fn exercise_typing(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::{
            input_peer, send_message_action::Kind, InputPeer, InputPeerUserCtor,
            MessagesSetTypingRequest, SendMessageAction, SendMessageCancelActionCtor,
            SendMessageTypingActionCtor,
        };

        let sender = connect(input, &input.identities[0]).await?;
        let receiver = connect(input, &input.identities[1]).await?;
        let outsider = connect(input, &input.identities[2]).await?;
        let sender_id = sender
            .scope
            .account_user_id()
            .context("missing sender account")?;
        let receiver_id = receiver
            .scope
            .account_user_id()
            .context("missing receiver account")?;
        let sender_session = AccountSession::with_transport(sender_id, sender.transport.clone());
        let receiver_session =
            AccountSession::with_transport(receiver_id, receiver.transport.clone());
        let before = account_positions(&receiver_session).await?;
        let (delivery, mut incoming) = tokio::sync::mpsc::unbounded_channel();
        let (unrelated, mut outside) = tokio::sync::mpsc::unbounded_channel();
        receiver
            .updates
            .register_update_listener(Arc::new(TypingProbe {
                sender_id,
                group_id: None,
                delivery,
            }))?;
        outsider
            .updates
            .register_update_listener(Arc::new(TypingProbe {
                sender_id,
                group_id: None,
                delivery: unrelated,
            }))?;

        for (kind, expected) in [
            (
                Kind::SendMessageTypingAction(SendMessageTypingActionCtor {}),
                true,
            ),
            (
                Kind::SendMessageCancelAction(SendMessageCancelActionCtor {}),
                false,
            ),
        ] {
            let response = sender_session
                .messages_set_typing(MessagesSetTypingRequest {
                    peer: Some(InputPeer {
                        kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                            user_id: receiver_id,
                            access_hash: 0,
                            app_id: None,
                        })),
                    }),
                    top_msg_id: None,
                    action: Some(SendMessageAction { kind: Some(kind) }),
                })
                .await
                .map_err(stage("private typing"))?;
            ensure!(response.result, "gateway rejected typing");
            let received = tokio::time::timeout(Duration::from_secs(5), incoming.recv())
                .await
                .context("no live typing event arrived")?;
            ensure!(received == Some(expected), "incorrect live typing state");
        }
        ensure!(
            account_positions(&receiver_session).await? == before,
            "typing changed receiver positions"
        );
        ensure!(
            tokio::time::timeout(Duration::from_millis(250), outside.recv())
                .await
                .is_err(),
            "typing reached an unrelated account"
        );
        sender
            .runtime
            .disconnect()
            .await
            .map_err(stage("sender disconnect"))?;
        receiver
            .runtime
            .disconnect()
            .await
            .map_err(stage("receiver disconnect"))?;
        outsider
            .runtime
            .disconnect()
            .await
            .map_err(stage("outsider disconnect"))?;
        Ok(serde_json::json!({
            "probe": "native-private-typing", "received": [true, false],
            "sender_id": sender_id.to_string(), "receiver_id": receiver_id.to_string(),
            "positions_unchanged": true, "outsider_received": false,
        }))
    }

    /// Verifies group typing through actual Auth, scoped WSS and current membership.
    async fn exercise_group_typing(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::{
            input_peer, send_message_action::Kind, InputPeer, InputPeerChatCtor,
            MessagesSetTypingRequest, SendMessageAction, SendMessageCancelActionCtor,
            SendMessageTypingActionCtor,
        };
        use mp_sdk_core::im::group_operations::{
            change_basic_group_membership, create_basic_group, GroupMembershipChange,
        };

        let creator = connect(input, &input.identities[0]).await?;
        let (auth_proxy, gateway) = input
            .group_typing_relay
            .as_ref()
            .map(|relay| (relay.auth_proxy.as_str(), &relay.gateway))
            .unwrap_or((&input.auth_proxy, &input.gateway));
        ensure!(
            gateway.scheme() == "wss" && gateway.host_str() == Some("127.0.0.1"),
            "only loopback WSS is allowed"
        );
        ensure!(
            Url::parse(auth_proxy)?.host_str() == Some("127.0.0.1"),
            "only the loopback credential proxy is allowed"
        );
        let member = connect_to(input, &input.identities[1], false, auth_proxy, gateway).await?;
        let observer = connect_to(input, &input.identities[2], false, auth_proxy, gateway).await?;
        let creator_id = creator.scope.account_user_id().context("creator missing")?;
        let member_id = member.scope.account_user_id().context("member missing")?;
        let observer_id = observer
            .scope
            .account_user_id()
            .context("observer missing")?;
        let group = create_basic_group(
            creator.transport.as_ref(),
            input.operation,
            "群输入状态验收",
            &[member_id],
        )
        .await?;
        let creator_session = AccountSession::with_transport(creator_id, creator.transport.clone());
        let member_session = AccountSession::with_transport(member_id, member.transport.clone());
        let observer_session =
            AccountSession::with_transport(observer_id, observer.transport.clone());
        let mut events = Vec::new();
        for link in [&creator, &member, &observer] {
            let (delivery, events_rx) = tokio::sync::mpsc::unbounded_channel();
            link.updates
                .register_update_listener(Arc::new(TypingProbe {
                    sender_id: creator_id,
                    group_id: Some(group.id),
                    delivery,
                }))?;
            events.push(events_rx);
        }
        let request = |active, app_id, top_msg_id| MessagesSetTypingRequest {
            peer: Some(InputPeer {
                kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                    chat_id: group.id,
                    app_id,
                })),
            }),
            top_msg_id,
            action: Some(SendMessageAction {
                kind: Some(if active {
                    Kind::SendMessageTypingAction(SendMessageTypingActionCtor {})
                } else {
                    Kind::SendMessageCancelAction(SendMessageCancelActionCtor {})
                }),
            }),
        };
        let before = account_positions(&member_session).await?;
        for active in [true, false] {
            ensure!(
                creator_session
                    .messages_set_typing(request(active, None, None))
                    .await
                    .context("basic group typing")?
                    .result
            );
            ensure!(
                tokio::time::timeout(Duration::from_secs(5), events[1].recv()).await?
                    == Some(active)
            );
        }
        ensure!(
            account_positions(&member_session).await? == before,
            "group typing changed a durable position"
        );
        ensure!(events[0].try_recv().is_err(), "typing echoed to the sender");
        ensure!(
            tokio::time::timeout(Duration::from_millis(250), events[2].recv())
                .await
                .is_err(),
            "typing reached a nonmember"
        );
        ensure!(matches!(
            observer_session
                .messages_set_typing(request(true, None, None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(matches!(
            creator_session
                .messages_set_typing(request(true, Some(creator.scope.app_id + 1), None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        ensure!(matches!(
            creator_session
                .messages_set_typing(request(true, None, Some(1)))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 400, .. },
                ..
            })
        ));

        change_basic_group_membership(
            creator.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            observer_id,
            GroupMembershipChange::Invite,
        )
        .await?;
        wait_for_membership_projection(
            &observer,
            group.id,
            observer_id,
            Some(GroupMemberRole::Member),
        )
        .await?;
        ensure!(
            creator_session
                .messages_set_typing(request(true, None, None))
                .await?
                .result
        );
        ensure!(
            tokio::time::timeout(Duration::from_secs(5), events[1].recv()).await? == Some(true)
        );
        ensure!(
            tokio::time::timeout(Duration::from_secs(5), events[2].recv()).await? == Some(true)
        );
        change_basic_group_membership(
            creator.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            member_id,
            GroupMembershipChange::Remove,
        )
        .await?;
        wait_for_membership_projection(&member, group.id, member_id, None).await?;
        ensure!(matches!(
            member_session
                .messages_set_typing(request(true, None, None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(
            creator_session
                .messages_set_typing(request(false, None, None))
                .await?
                .result
        );
        ensure!(
            tokio::time::timeout(Duration::from_secs(5), events[2].recv()).await? == Some(false)
        );
        ensure!(
            tokio::time::timeout(Duration::from_millis(250), events[1].recv())
                .await
                .is_err(),
            "typing reached a removed member"
        );
        for link in [creator, member, observer] {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-group-typing","group_id":group.id.to_string(),"received":[true,false],
            "positions_unchanged":true, "nonmember_denied":true, "removed_member_denied":true,
            "second_recipient_after_invite":true,"cross_app_denied":true,"thread_selector_denied":true,
            "relayed_across_nodes": gateway != &input.gateway}),
        )
    }

    /// Waits for a committed list position without requesting a new server snapshot.
    async fn wait_for_pin(link: &Link, peer: i64, pinned: bool) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Some(dialog) = link.updates.get_dialog(1, peer).await? {
                    if dialog.is_pinned == pinned && (dialog.pinned_order > 0) == pinned {
                        return Ok::<_, RpcError>(());
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("pin did not arrive in the account dialog cache")??;
        Ok(())
    }

    /// Verifies an owner's online pin and offline removal across authenticated devices.
    async fn exercise_dialog_pin(input: &Input) -> Result<serde_json::Value> {
        let observer_identity = input
            .cold_device
            .as_ref()
            .context("second owner device required")?;
        let owner = connect(input, &input.identities[0]).await?;
        let peer = connect(input, &input.identities[1]).await?;
        let outsider = connect(input, &input.identities[2]).await?;
        let observer = connect(input, observer_identity).await?;
        let owner_id = owner.scope.account_user_id().context("missing owner")?;
        let peer_id = peer.scope.account_user_id().context("missing peer")?;
        let outsider_id = outsider
            .scope
            .account_user_id()
            .context("missing outsider")?;
        ensure!(
            observer.scope.account_user_id() == Some(owner_id),
            "observer must own the dialog"
        );
        let owner_account = AccountSession::with_transport(owner_id, owner.transport.clone());
        let peer_account = AccountSession::with_transport(peer_id, peer.transport.clone());
        let outsider_account =
            AccountSession::with_transport(outsider_id, outsider.transport.clone());
        let targets = [
            (peer_id, 705, "较早的私聊"),
            (outsider_id, 706, "较新的私聊"),
        ];
        for (target, random_id, text) in targets {
            if target == outsider_id {
                // The local dialog projection compares timestamps at whole-second resolution.
                tokio::time::sleep(Duration::from_millis(1_100)).await;
            }
            let conversation = ConversationRef {
                kind: ConversationKind::Dm as i32,
                user_lo: owner_id.min(target),
                user_hi: owner_id.max(target),
                ..Default::default()
            };
            send_history_text(&owner_account, &conversation, random_id, text).await?;
        }
        wait_for_pin(&observer, peer_id, false).await?;
        wait_for_pin(&observer, outsider_id, false).await?;
        wait_for_pin(&peer, owner_id, false).await?;
        let before = observer.updates.get_dialogs_page(0, 10, 0).await?;
        ensure!(
            before.dialogs.len() == 2 && before.dialogs[0].peer_id == outsider_id,
            "fixture did not start with the newer unpinned dialog first: {:?}",
            before
                .dialogs
                .iter()
                .map(|dialog| (dialog.peer_id, dialog.updated_at))
                .collect::<Vec<_>>()
        );
        let initial_owner = account_positions(&owner_account).await?;
        let initial_peer = account_positions(&peer_account).await?;
        ensure!(
            owner_account
                .set_private_dialog_pin(peer_id, true)
                .await
                .map_err(stage("owner pin"))?,
            "pin was rejected"
        );
        wait_for_pin(&observer, peer_id, true).await?;
        let page = observer.updates.get_dialogs_page(0, 10, 0).await?;
        ensure!(
            page.dialogs
                .first()
                .is_some_and(|dialog| dialog.peer_id == peer_id),
            "pin order was not applied"
        );
        ensure!(
            matches!(
                outsider_account.set_private_dialog_pin(peer_id, true).await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "an account without this dialog could pin it"
        );
        observer.runtime.disconnect().await?;
        drop(observer);
        ensure!(
            owner_account.set_private_dialog_pin(peer_id, false).await?,
            "unpin failed"
        );
        let observer = connect(input, observer_identity).await?;
        wait_for_pin(&observer, peer_id, false).await?;
        ensure!(
            owner_account.set_private_dialog_pin(peer_id, true).await?,
            "repin failed"
        );
        wait_for_pin(&observer, peer_id, true).await?;
        let final_owner = account_positions(&owner_account).await?;
        ensure!(
            (final_owner.0, final_owner.1, final_owner.2)
                == (initial_owner.0, initial_owner.1, initial_owner.2 + 3),
            "pin operations did not stay in the owner's state stream"
        );
        ensure!(
            account_positions(&peer_account).await? == initial_peer,
            "pin changed the other account's positions"
        );
        wait_for_pin(&peer, owner_id, false).await?;
        for link in [observer, owner, peer, outsider] {
            link.runtime.disconnect().await?;
        }
        Ok(serde_json::json!({
            "probe": "native-private-dialog-pin", "owner_id": owner_id.to_string(), "peer_id": peer_id.to_string(),
            "ordered_on_second_device": true, "offline_removal_recovered": true,
            "peer_positions_unchanged": true, "nonexistent_dialog_denied": true, "owner_seq_delta": 3,
        }))
    }

    /// Checks an ordinary member's account-local pin across pushes, reconnect and rejoining.
    async fn exercise_group_dialog_pin(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::{
            input_dialog_peer, input_peer, InputDialogPeer, InputDialogPeerCtor, InputPeer,
            InputPeerChatCtor, MessagesToggleDialogPinRequest,
        };
        use mp_sdk_core::im::group_operations::{
            change_basic_group_membership, create_basic_group, GroupMembershipChange,
        };
        const CHAT_PEER_TYPE: i32 = ConversationKind::Chat as i32;

        let creator = connect(input, &input.identities[0]).await?;
        let member = connect(input, &input.identities[1]).await?;
        let outsider = connect(input, &input.identities[2]).await?;
        let member_device = input
            .cold_device
            .as_ref()
            .context("second member device required")?;
        let observer = connect(input, member_device).await?;
        let creator_id = creator.scope.account_user_id().context("creator missing")?;
        let member_id = member.scope.account_user_id().context("member missing")?;
        let outsider_id = outsider
            .scope
            .account_user_id()
            .context("outsider missing")?;
        ensure!(observer.scope.account_user_id() == Some(member_id));
        let member_session = AccountSession::with_transport(member_id, member.transport.clone());
        let outsider_session =
            AccountSession::with_transport(outsider_id, outsider.transport.clone());
        let group = create_basic_group(
            creator.transport.as_ref(),
            input.operation,
            "群置顶验收",
            &[member_id],
        )
        .await?;
        let private = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: creator_id.min(member_id),
            user_hi: creator_id.max(member_id),
            ..Default::default()
        };
        send_history_text(&member_session, &private, 6201, "混合会话排序").await?;
        wait_for_pin(&observer, creator_id, false).await?;
        ensure!(
            member_session
                .set_private_dialog_pin(creator_id, true)
                .await?
        );
        wait_for_pin(&observer, creator_id, true).await?;

        let request = |pinned, app_id| MessagesToggleDialogPinRequest {
            pinned: Some(pinned),
            peer: Some(InputDialogPeer {
                kind: Some(input_dialog_peer::Kind::InputDialogPeer(
                    InputDialogPeerCtor {
                        peer: Some(InputPeer {
                            kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                                chat_id: group.id,
                                app_id,
                            })),
                        }),
                    },
                )),
            }),
        };
        let initial = account_positions(&member_session).await?;
        ensure!(member_session
            .messages_toggle_dialog_pin(request(true, None))
            .await
            .context("ordinary member group pin")?);
        ensure!(
            member_session
                .messages_toggle_dialog_pin(request(true, None))
                .await?
        );
        ensure!(matches!(
            outsider_session
                .messages_toggle_dialog_pin(request(true, None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(matches!(
            member_session
                .messages_toggle_dialog_pin(request(true, Some(member.scope.app_id + 1)))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        let committed = account_positions(&member_session).await?;
        ensure!(
            committed == (initial.0, initial.1, initial.2 + 1),
            "repeated pin changed account positions"
        );

        wait_for_membership_projection(
            &observer,
            group.id,
            member_id,
            Some(GroupMemberRole::Member),
        )
        .await?;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let dialogs = observer.updates.get_dialogs_page(0, 1, 0).await?.dialogs;
                if dialogs.first().is_some_and(|row| {
                    row.peer_type == CHAT_PEER_TYPE
                        && row.peer_id == group.id
                        && row.pinned_order == 2
                }) {
                    return Ok::<_, RpcError>(());
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("group pin did not reach the first page on the second device")??;
        let creator_dialog = creator.updates.get_dialog(CHAT_PEER_TYPE, group.id).await?;
        ensure!(
            creator_dialog.is_some_and(|row| !row.is_pinned),
            "member pin leaked to creator"
        );
        let cold_device = input
            .group_pin_cold_device
            .as_ref()
            .context("new member device required")?;
        let cold = connect(input, cold_device).await?;
        let cold_page = cold.updates.get_dialogs_page(0, 1, 0).await?;
        ensure!(
            cold_page
                .dialogs
                .first()
                .is_some_and(|row| row.peer_type == CHAT_PEER_TYPE
                    && row.peer_id == group.id
                    && row.pinned_order == 2),
            "fresh snapshot did not recover group rank"
        );
        let filtered = member_session
            .messages_get_dialogs(MessagesGetDialogsRequest {
                include_basic_groups: true,
                exclude_pinned: Some(true),
                limit: 10,
                ..Default::default()
            })
            .await?;
        ensure!(
            filtered.items.iter().all(|item| item
                .conversation
                .as_ref()
                .is_none_or(|dialog| dialog.id != group.id)),
            "pinned group ignored the snapshot exclusion flag"
        );
        cold.runtime.disconnect().await?;
        ensure!(
            member_session
                .set_basic_group_dialog_pin(group.id, false)
                .await?
        );
        ensure!(
            member_session
                .set_basic_group_dialog_pin(group.id, true)
                .await?
        );

        observer.runtime.disconnect().await?;
        drop(observer);
        change_basic_group_membership(
            creator.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            member_id,
            GroupMembershipChange::Remove,
        )
        .await?;
        ensure!(matches!(
            member_session
                .messages_toggle_dialog_pin(request(false, None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        change_basic_group_membership(
            creator.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            member_id,
            GroupMembershipChange::Invite,
        )
        .await?;
        let observer = connect(input, member_device).await?;
        let dialogs = observer.updates.get_dialogs_page(0, 10, 0).await?.dialogs;
        ensure!(dialogs
            .first()
            .is_some_and(|row| row.peer_type == ConversationKind::Dm as i32
                && row.peer_id == creator_id
                && row.pinned_order == 1));
        ensure!(
            dialogs.iter().any(|row| row.peer_type == CHAT_PEER_TYPE
                && row.peer_id == group.id
                && !row.is_pinned
                && row.pinned_order == 0),
            "a prior membership retained its pin after offline removal and rejoin"
        );
        for link in [observer, member, creator, outsider] {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-group-dialog-pin","group_id":group.id.to_string(),"mixed_order_on_second_device":true,"cold_snapshot":true,
            "owner_only":true,"idempotent":true,"outsider_denied":true,"cross_app_denied":true,
            "removed_member_denied":true,"offline_remove_and_rejoin_unpinned":true}),
        )
    }

    /// Proves stable replay across a full bearer replacement and authorized reads by three users.
    async fn exercise(input: Input) -> Result<serde_json::Value> {
        ensure!(
            input.identities.len() == 3 && !input.operation.is_nil(),
            "three identities and a stable operation required"
        );
        ensure!(
            input.gateway.scheme() == "wss" && input.gateway.host_str() == Some("127.0.0.1"),
            "only loopback WSS is allowed"
        );
        ensure!(
            input.storage_root.is_absolute(),
            "absolute fixture storage required"
        );
        std::fs::create_dir_all(&input.storage_root)?;
        if let Some(fixtures) = &input.receiving_media {
            return exercise_receiving_media(&input, fixtures).await;
        }
        if input.verify_attachment {
            return exercise_attachment(&input).await;
        }
        if input.verify_direct_multipart {
            return exercise_direct_multipart(&input).await;
        }
        if input.verify_typing {
            return exercise_typing(&input).await;
        }
        if input.verify_group_typing {
            return exercise_group_typing(&input).await;
        }
        if input.verify_dialog_pin {
            return exercise_dialog_pin(&input).await;
        }
        if input.verify_group_dialog_pin {
            return exercise_group_dialog_pin(&input).await;
        }
        if input.verify_message_search && !input.verify_history {
            return exercise_private_message_search(&input).await;
        }
        if input.verify_dialog_unread && !input.verify_history {
            return exercise_dialog_unread(&input).await;
        }
        if input.verify_forward && !input.verify_history {
            return exercise_forward(&input).await;
        }
        if input.verify_text_edit && !input.verify_history {
            return exercise_text_edit(&input).await;
        }
        if input.verify_retraction && !input.verify_history {
            return exercise_retraction(&input).await;
        }
        if input.verify_reactions {
            return exercise_reactions(&input).await;
        }
        if input.verify_membership_actions {
            return exercise_membership_actions(&input).await;
        }
        if input.verify_group_info {
            return exercise_group_info(&input).await;
        }
        let mut links = Vec::new();
        for identity in &input.identities {
            links.push(connect(&input, identity).await?);
        }
        let original_scope = links[0].scope.clone();
        let invited = [
            links[1].scope.account_user_id().unwrap(),
            links[2].scope.account_user_id().unwrap(),
        ];
        ensure!(
            links
                .iter()
                .all(|link| link.scope.app_id == original_scope.app_id),
            "application scope differs"
        );
        if let Some(value) = &input.read_group {
            let group_id = value.parse::<i64>().context("invalid read group")?;
            ensure!(
                group_id > 0 && group_id.to_string() == *value,
                "invalid read group"
            );
            let views = current_views(&links, group_id).await?;
            for link in links {
                link.runtime
                    .disconnect()
                    .await
                    .map_err(stage("close read bearer"))?;
            }
            return Ok(
                serde_json::json!({"probe":"native-group-operations","group_id":value,"views":views}),
            );
        }
        let path = input.storage_root.join("group-operations.sqlite");
        let store = open(path.clone(), original_scope.clone()).await?;
        store
            .queue(input.operation, "原生稳定建群验收", &invited)
            .await
            .map_err(stage("queue group"))?;
        let receipts = Arc::new(Mutex::new(vec![]));
        let observed = ObserveReceipt {
            inner: links[0].transport.clone(),
            drop_next: AtomicBool::new(true),
            receipts: receipts.clone(),
            path: path.clone(),
            operation: input.operation,
        };
        ensure!(
            matches!(
                store.dispatch_next(&observed).await,
                Err(SdkError {
                    diagnostic: SdkErrorKind::NetworkError(_),
                    ..
                })
            ),
            "unknown ACK was not retained"
        );
        ensure!(
            store
                .status(input.operation)
                .await
                .map_err(stage("unknown status"))?
                == Some(GroupCreationStatus::Queued),
            "operation settled before local confirmation"
        );
        drop(observed);
        drop(store);
        let old = links.remove(0);
        old.runtime
            .disconnect()
            .await
            .map_err(stage("retire original bearer"))?;
        drop(old);
        let replacement = connect(&input, &input.identities[0]).await?;
        ensure!(
            replacement.scope == original_scope,
            "scope changed on bearer replacement"
        );
        links.insert(0, replacement);
        let store = open(path, original_scope.clone()).await?;
        let observed = ObserveReceipt {
            inner: links[0].transport.clone(),
            drop_next: AtomicBool::new(false),
            receipts: receipts.clone(),
            path: input.storage_root.join("group-operations.sqlite"),
            operation: input.operation,
        };
        ensure!(
            store
                .dispatch_next(&observed)
                .await
                .map_err(stage("replay original group"))?,
            "pending operation missing"
        );
        let Some(GroupCreationStatus::Created(group)) = store
            .status(input.operation)
            .await
            .map_err(stage("confirmed status"))?
        else {
            return Err(anyhow!("canonical group outcome missing"));
        };
        let actual = receipts
            .lock()
            .map_err(|_| anyhow!("receipt lock unavailable"))?
            .clone();
        ensure!(
            actual == vec![(group.id, false), (group.id, true)],
            "server replay did not return the original group"
        );
        ensure!(
            !store
                .dispatch_next(&observed)
                .await
                .map_err(stage("settled queue"))?,
            "confirmed operation resent"
        );
        let replay = mp_sdk_core::im::group_operations::create_basic_group(
            links[0].transport.as_ref(),
            input.operation,
            " 原生稳定建群验收 ",
            &[invited[1], invited[0]],
        )
        .await
        .map_err(stage("replay the browser SDK contract"))?;
        ensure!(
            replay == group,
            "direct SDK returned a different group for the same operation"
        );
        ensure!(
            matches!(
                mp_sdk_core::im::group_operations::create_basic_group(
                    links[0].transport.as_ref(),
                    input.operation,
                    "变更原请求冲突",
                    &invited,
                )
                .await,
                Err(SdkError {
                    diagnostic: SdkErrorKind::Api { code: 409, .. },
                    ..
                })
            ),
            "same operation with a different title did not conflict"
        );
        let views = current_views(&links, group.id).await?;
        ensure!(
            views.iter().all(|view| view["members"] == 3),
            "created group roster unavailable"
        );
        let history = if input.verify_history {
            Some(exercise_group_history(&input, &mut links, &store, &group).await?)
        } else {
            None
        };
        for link in links {
            link.runtime
                .disconnect()
                .await
                .map_err(stage("close fixture bearer"))?;
        }
        Ok(
            serde_json::json!({"probe":"native-group-operations","operation":input.operation,"group_id":group.id.to_string(),"app_id":original_scope.app_id.to_string(),"creator_id":original_scope.account_user_id().unwrap().to_string(),"replay_markers":[false,true],"views":views,"ack_fault":"after actual RPC response and before local persistence","browser_sdk_shared_rpc_replayed":true,"changed_intent_rejected":true,"history":history}),
        )
    }

    /// Confirms that title and description use separate writes and reach the current group roster.
    async fn exercise_group_info(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::{
            input_peer, InputPeer, InputPeerChatCtor, MessagesEditChatAboutRequest,
            MessagesEditChatAboutResponse, MessagesEditChatTitleRequest,
            MessagesEditChatTitleResponse,
        };
        use mp_sdk_core::im::group_operations::{
            change_basic_group_membership, create_basic_group, edit_basic_group_info,
            GroupInfoEdit, GroupMembershipChange,
        };

        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let carol = connect(input, &input.identities[2]).await?;
        let b = bob
            .scope
            .account_user_id()
            .context("second member missing")?;
        let c = carol
            .scope
            .account_user_id()
            .context("third member missing")?;
        let group = create_basic_group(
            alice.transport.as_ref(),
            input.operation,
            "原群资料",
            &[b, c],
        )
        .await?;
        let initial = fetch_current_group(alice.transport.as_ref(), group.id).await?;
        let title = |value: &str| {
            MessagesEditChatTitleRequest {
                chat_id: group.id,
                title: value.into(),
            }
            .encode_to_vec()
        };
        let about = |value: &str, app_id| {
            MessagesEditChatAboutRequest {
                peer: Some(InputPeer {
                    kind: Some(input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                        chat_id: group.id,
                        app_id,
                    })),
                }),
                about: value.into(),
            }
            .encode_to_vec()
        };
        let title_method = ApiMethodId::ApiMessagesEditchattitle as i32;
        let about_method = ApiMethodId::ApiMessagesEditchatabout as i32;
        let member_session = AccountSession::with_transport(b, bob.transport.clone());
        let before = account_positions(&member_session).await?;
        let renamed = alice
            .transport
            .call_with_response(title_method, title("  新群名称  "))
            .await
            .context("creator group title")?;
        ensure!(MessagesEditChatTitleResponse::decode(renamed.as_slice())?
            .result
            .is_some());
        wait_for_group_info(&bob, group.id, "新群名称", "").await?;
        let renamed = fetch_current_group(bob.transport.as_ref(), group.id).await?;
        ensure!(
            renamed.revision == initial.revision + 1
                && renamed.member_revision == initial.member_revision
        );
        edit_basic_group_info(
            alice.transport.as_ref(),
            group.id,
            GroupInfoEdit::Title("新群名称"),
        )
        .await?;
        ensure!(
            account_positions(&member_session).await? == (before.0, before.1, before.2 + 1),
            "identical edit allocated another position"
        );
        ensure!(matches!(
            bob.transport
                .call_with_response(title_method, title("普通成员修改"))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        ensure!(matches!(
            bob.transport
                .call_with_response(about_method, about("普通成员修改", None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        ensure!(matches!(
            alice
                .transport
                .call_with_response(
                    about_method,
                    about("其他应用", Some(alice.scope.app_id + 1))
                )
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        ensure!(matches!(
            alice
                .transport
                .call_with_response(title_method, title(" "))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 400, .. },
                ..
            })
        ));
        ensure!(matches!(
            edit_basic_group_info(
                alice.transport.as_ref(),
                group.id,
                GroupInfoEdit::About(&"文".repeat(513))
            )
            .await,
            Err(SdkError {
                diagnostic: SdkErrorKind::Api { code: 400, .. },
                ..
            })
        ));

        carol.runtime.disconnect().await?;
        drop(carol);
        let description = alice
            .transport
            .call_with_response(about_method, about("新的群简介", None))
            .await
            .context("creator group description")?;
        ensure!(MessagesEditChatAboutResponse::decode(description.as_slice())?.result);
        let carol = connect(input, &input.identities[2]).await?;
        wait_for_group_info(&carol, group.id, "新群名称", "新的群简介").await?;
        let confirmed = fetch_current_group(carol.transport.as_ref(), group.id).await?;
        ensure!(
            confirmed.revision == initial.revision + 2
                && confirmed.member_revision == initial.member_revision
        );
        edit_basic_group_info(
            alice.transport.as_ref(),
            group.id,
            GroupInfoEdit::About("  "),
        )
        .await?;
        wait_for_group_info(&bob, group.id, "新群名称", "").await?;
        change_basic_group_membership(
            alice.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            b,
            GroupMembershipChange::SetAdmin(true),
        )
        .await?;
        ensure!(matches!(
            edit_basic_group_info(
                bob.transport.as_ref(),
                group.id,
                GroupInfoEdit::Title("缺少变更资料权限")
            )
            .await,
            Err(SdkError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        change_basic_group_membership(
            alice.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            c,
            GroupMembershipChange::Remove,
        )
        .await?;
        ensure!(matches!(
            carol
                .transport
                .call_with_response(about_method, about("离群后修改", None))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        for link in [alice, bob, carol] {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-group-info","group_id":group.id.to_string(),
            "online_confirmed":true, "offline_recovered":true, "unchanged_member_revision":true,
            "idempotent_no_extra_position":true, "member_denied":true, "admin_without_permission_denied":true,
            "about_cleared":true, "about_length_validated":true, "removed_denied":true,"cross_app_denied":true}),
        )
    }

    /// Reads the recipient's actual stored state rather than issuing a fresh profile request.
    async fn wait_for_group_info(link: &Link, group: i64, title: &str, about: &str) -> Result<()> {
        use im_protocol::protocol::{chat, chat_full, messages_chat_full, MessagesChatFull};
        let key = format!("chat:{group}");
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let data = link.storage.get_envelope_state_entry(&link.scope, &key).await?.and_then(|entry| entry.data);
                if let Some(data) = data {
                    let snapshot = MessagesChatFull::decode(data.as_slice()).map_err(|e| RpcError::Serialization(e.to_string()))?;
                    if let Some(messages_chat_full::Kind::MessagesChatFull(result)) = snapshot.kind {
                        if matches!(result.chats.first().and_then(|chat| chat.kind.as_ref()),
                            Some(chat::Kind::Chat(chat)) if chat.id == group && chat.title == title)
                            && matches!(result.full_chat.and_then(|chat| chat.kind), Some(chat_full::Kind::ChatFull(full)) if full.about == about)
                        {
                            return Ok::<_, RpcError>(());
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }).await.context("group information did not reach the account state")??;
        Ok(())
    }

    /// Exercises the shared browser RPC paths and the three real users' current access.
    async fn exercise_membership_actions(input: &Input) -> Result<serde_json::Value> {
        use mp_sdk_core::im::group_operations::{
            change_basic_group_membership, create_basic_group, GroupMembershipChange as Change,
        };
        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let carol = connect(input, &input.identities[2]).await?;
        let a = alice.scope.account_user_id().context("missing creator")?;
        let b = bob
            .scope
            .account_user_id()
            .context("missing second member")?;
        let c = carol
            .scope
            .account_user_id()
            .context("missing third member")?;
        let group = create_basic_group(
            alice.transport.as_ref(),
            input.operation,
            "群成员操作验收",
            &[b, c],
        )
        .await?;
        ensure!(group.id > 9_007_199_254_740_992);
        let change = |transport: Arc<ProtocolClientRpcTransport>, id, target, command| {
            let group_id = group.id;
            async move {
                change_basic_group_membership(transport.as_ref(), id, group_id, target, command)
                    .await
            }
        };
        for command in [Change::Invite, Change::Remove, Change::SetAdmin(true)] {
            ensure!(
                matches!(
                    change(bob.transport.clone(), Uuid::new_v4(), c, command).await,
                    Err(SdkError {
                        diagnostic: SdkErrorKind::Api { code: 403, .. },
                        ..
                    })
                ),
                "ordinary member was allowed to mutate the roster"
            );
        }
        let before = fetch_current_group(alice.transport.as_ref(), group.id).await?;
        let promote = Uuid::new_v4();
        let promoted = change(alice.transport.clone(), promote, b, Change::SetAdmin(true)).await?;
        let GroupInvitationStatus::Completed {
            changed: true,
            member_revision: promoted_revision,
            ..
        } = promoted
        else {
            return Err(anyhow!("expected committed administrator promotion"));
        };
        ensure!(promoted_revision == before.member_revision + 1);
        let admin = fetch_current_group(bob.transport.as_ref(), group.id).await?;
        ensure!(
            admin.self_role == GroupMemberRole::Admin
                && admin.member_revision == promoted_revision
                && admin
                    .admin_rights
                    .is_some_and(|rights| rights.invite_users == Some(true)
                        && rights.ban_users == Some(true))
        );
        wait_for_membership_projection(&bob, group.id, b, Some(GroupMemberRole::Admin)).await?;
        ensure!(
            matches!(
                change(alice.transport.clone(), promote, b, Change::SetAdmin(false)).await,
                Err(SdkError {
                    diagnostic: SdkErrorKind::Api { code: 409, .. },
                    ..
                })
            ),
            "changed intent did not conflict"
        );

        let sender = AccountSession::with_transport(a, alice.transport.clone());
        let first = send_history_text(&sender, &group, 8741, "当前成员的历史").await?;
        let history = MessagesGetHistoryRequest {
            conversation: Some(group.clone()),
            limit: 10,
            ..Default::default()
        };
        ensure!(history_positions(&carol, history.clone()).await? == [first]);
        let remove = Uuid::new_v4();
        let removed = change(bob.transport.clone(), remove, c, Change::Remove).await?;
        ensure!(
            matches!(removed, GroupInvitationStatus::Completed { changed: true, member_revision, .. } if member_revision == promoted_revision + 1)
        );
        wait_for_membership_projection(&carol, group.id, c, None).await?;
        ensure!(matches!(
            fetch_current_group(carol.transport.as_ref(), group.id).await,
            Err(SdkError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(matches!(
            history_positions(&carol, history.clone()).await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        let removed_member = AccountSession::with_transport(c, carol.transport.clone());
        ensure!(
            matches!(
                removed_member
                    .messages_send(history_text_request(&group, 8744, "离群后不可发送"))
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "removed member retained write access"
        );
        let hidden = send_history_text(&sender, &group, 8742, "离群期间").await?;
        let invite = Uuid::new_v4();
        ensure!(
            matches!(change(bob.transport.clone(), invite, c, Change::Invite).await?,
            GroupInvitationStatus::Completed { changed: true, member_revision, .. } if member_revision == promoted_revision + 2)
        );
        wait_for_membership_projection(&carol, group.id, c, Some(GroupMemberRole::Member)).await?;
        ensure!(
            change(bob.transport.clone(), remove, c, Change::Remove).await? == removed,
            "removal replay changed the original receipt"
        );
        let last = send_history_text(&sender, &group, 8743, "再次入群后").await?;
        ensure!(
            first < hidden
                && hidden < last
                && history_positions(&carol, history).await? == [last, first]
        );
        let demote = Uuid::new_v4();
        ensure!(
            matches!(change(alice.transport.clone(), demote, b, Change::SetAdmin(false)).await?,
            GroupInvitationStatus::Completed { changed: true, member_revision, .. } if member_revision == promoted_revision + 3)
        );
        wait_for_membership_projection(&bob, group.id, b, Some(GroupMemberRole::Member)).await?;
        ensure!(
            change(alice.transport.clone(), promote, b, Change::SetAdmin(true)).await? == promoted
        );
        ensure!(
            matches!(
                change(bob.transport.clone(), Uuid::new_v4(), c, Change::Remove).await,
                Err(SdkError {
                    diagnostic: SdkErrorKind::Api { code: 403, .. },
                    ..
                })
            ),
            "old promotion replay restored privileges"
        );
        let links = [alice, bob, carol];
        let views = current_views(&links, group.id).await?;
        ensure!(views.iter().all(|view| view["members"] == 3
            && view["member_revision"] == (promoted_revision + 3).to_string()));
        for link in links {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-group-membership-actions", "group_id":group.id.to_string(),
            "member_forbidden":true,"role_and_removal_replay_stable":true,"changed_intent_denied":true,
            "removed_access_denied":true,"membership_gap_hidden":true,"account_state_propagated":true,"current_views":views}),
        )
    }

    /// Reads the stored account snapshot to verify propagation beyond a fresh RPC query.
    async fn wait_for_membership_projection(
        link: &Link,
        group: i64,
        user: i64,
        expected: Option<GroupMemberRole>,
    ) -> Result<()> {
        let key = format!("chat:{group}");
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Some(state) = link
                    .storage
                    .get_envelope_state_entry(&link.scope, &key)
                    .await?
                {
                    if state.removed && expected.is_none() {
                        return Ok(());
                    }
                    if let (false, Some(data), Some(expected)) =
                        (state.removed, state.data, expected)
                    {
                        if projected_roster_role(&data, user)? == Some(expected) {
                            return Ok(());
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("current account roster did not propagate")?
    }

    /// Extracts the account's current member role from a canonical roster state entry.
    fn projected_roster_role(data: &[u8], user: i64) -> Result<Option<GroupMemberRole>> {
        use im_protocol::protocol::{
            chat_full, chat_participant, chat_participants, messages_chat_full, MessagesChatFull,
        };
        let Some(messages_chat_full::Kind::MessagesChatFull(view)) =
            MessagesChatFull::decode(data)?.kind
        else {
            return Ok(None);
        };
        let Some(chat_full::Kind::ChatFull(chat)) = view.full_chat.and_then(|value| value.kind)
        else {
            return Ok(None);
        };
        let Some(chat_participants::Kind::ChatParticipants(roster)) =
            chat.participants.and_then(|value| value.kind)
        else {
            return Ok(None);
        };
        Ok(roster
            .participants
            .into_iter()
            .find_map(|member| match member.kind {
                Some(chat_participant::Kind::ChatParticipantAdmin(row)) if row.user_id == user => {
                    Some(GroupMemberRole::Admin)
                }
                Some(chat_participant::Kind::ChatParticipant(row)) if row.user_id == user => {
                    Some(GroupMemberRole::Member)
                }
                Some(chat_participant::Kind::ChatParticipantCreator(row))
                    if row.user_id == user =>
                {
                    Some(GroupMemberRole::Creator)
                }
                _ => None,
            }))
    }

    /// Sends real attachment files to both a private chat and an ordinary group.
    async fn exercise_receiving_media(
        input: &Input,
        fixtures: &[ReceivingMediaFixture],
    ) -> Result<serde_json::Value> {
        ensure!(
            fixtures.len() == 4,
            "four canonical media fixtures required"
        );
        let sender = connect(input, &input.identities[0]).await?;
        let recipient = connect(input, &input.identities[1]).await?;
        let outsider = connect(input, &input.identities[2]).await?;
        let sender_wire = connect_attachment_file(input, &input.identities[0], &sender).await?;
        let recipient_wire =
            connect_attachment_file(input, &input.identities[1], &recipient).await?;
        let outsider_wire = connect_attachment_file(input, &input.identities[2], &outsider).await?;
        let uploader = FileProtocolClient::from_file_runtime(&sender_wire);
        let downloader = FileProtocolClient::from_file_runtime(&recipient_wire);
        let uninvited = FileProtocolClient::from_file_runtime(&outsider_wire);
        let a = sender
            .scope
            .account_user_id()
            .context("fixture sender missing")?;
        let b = recipient
            .scope
            .account_user_id()
            .context("fixture recipient missing")?;
        let account = AccountSession::with_transport(a, sender.transport.clone());
        let groups = open(
            input.storage_root.join("attachment-group.sqlite"),
            sender.scope.clone(),
        )
        .await?;
        groups
            .queue(input.operation, "附件联验群", &[b])
            .await
            .map_err(stage("queue attachment group"))?;
        ensure!(
            groups
                .dispatch_next(sender.transport.as_ref())
                .await
                .map_err(stage("create attachment group"))?,
            "attachment group request missing"
        );
        let Some(GroupCreationStatus::Created(group)) = groups
            .status(input.operation)
            .await
            .map_err(stage("read attachment group receipt"))?
        else {
            return Err(anyhow!("attachment group was not confirmed"));
        };
        let private = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: a.min(b),
            user_hi: a.max(b),
            ..Default::default()
        };
        let group_scope = ConversationRef {
            kind: ConversationKind::Chat as i32,
            id: group.id,
            ..Default::default()
        };
        let mut receipts = Vec::new();
        let mut private_files = Vec::new();
        let mut group_files = Vec::new();
        for (scope_index, (label, conversation)) in
            [("private", private), ("group", group_scope.clone())]
                .iter()
                .enumerate()
        {
            for (index, fixture) in fixtures.iter().enumerate() {
                let kind = match fixture.kind.as_str() {
                    "photo" => MediaType::Photo,
                    "video" => MediaType::Video,
                    "audio" => MediaType::Audio,
                    "file" => MediaType::File,
                    _ => return Err(anyhow!("unknown fixture kind")),
                };
                let bytes = STANDARD
                    .decode(&fixture.bytes)
                    .map_err(|_| anyhow!("invalid encoded media fixture"))?;
                ensure!(
                    !bytes.is_empty() && bytes.len() <= 8192,
                    "invalid media fixture length"
                );
                let digest = hex::encode(Sha256::digest(&bytes));
                let (file_id, verified_kind) = uploader
                    .upload_message_attachment(
                        FileUploadRequest {
                            bucket: "private".into(),
                            filename: fixture.filename.clone(),
                            data: bytes.clone(),
                            conversation: Some(conversation.clone()),
                            client_file_id: format!("{}-{label}-{index}", input.operation),
                            ..Default::default()
                        },
                        || false,
                        |_| {},
                    )
                    .await
                    .map_err(stage("upload media variety"))?;
                ensure!(
                    verified_kind == kind,
                    "attachment category differed from fixture"
                );
                let caption = if kind == MediaType::Photo {
                    "来自已提交消息的图片".to_owned()
                } else {
                    String::new()
                };
                send_media_attachment(
                    &account,
                    conversation,
                    file_id.clone(),
                    kind,
                    caption,
                    151_001 + (scope_index * 10 + index) as i64,
                )
                .await?;
                let request = FileDownloadRequest {
                    file_id,
                    bucket: Some("private".into()),
                    ..Default::default()
                };
                let downloaded = downloader
                    .download_attachment(&request.file_id, bytes.len() as i64, &fixture.mime_type)
                    .await
                    .map_err(stage("download media variety"))?;
                ensure!(
                    downloaded == bytes,
                    "downloaded media type or bytes differed"
                );
                if input.verify_media_access_changes {
                    let readback = MediaReadback {
                        file_id: request.file_id.clone(),
                        size: bytes.len() as i64,
                        mime_type: fixture.mime_type.clone(),
                        digest: digest.clone(),
                    };
                    if *label == "group" {
                        group_files.push(readback);
                    } else {
                        private_files.push(readback);
                    }
                }
                ensure!(
                    uninvited.download(request).await.is_err(),
                    "active outsider downloaded a restricted attachment"
                );
                receipts.push(
                    serde_json::json!({"conversation": label, "kind": fixture.kind,
                    "bytes": bytes.len(), "sha256": digest, "mime_type": fixture.mime_type}),
                );
            }
        }
        recipient
            .updates
            .trigger_updates_sync_once()
            .await
            .map_err(stage("commit canonical attachment difference"))?;
        for (kind, peer_id) in [(1, a), (2, group.id)] {
            let local = recipient
                .updates
                .get_local_messages_backward(kind, peer_id, i64::MAX, 20)
                .await
                .map_err(stage("read synchronized attachment timeline"))?;
            ensure!(
                local.iter().filter(|message| message.from_id == a).count() == 4,
                "synchronized attachment timeline did not retain all four messages"
            );
        }
        let access_changes = if input.verify_media_access_changes {
            Some(
                exercise_media_access_changes(
                    input,
                    &sender,
                    &recipient,
                    &uploader,
                    &downloader,
                    &group_scope,
                    &private_files,
                    &group_files,
                )
                .await?,
            )
        } else {
            None
        };
        for runtime in [sender_wire, recipient_wire, outsider_wire] {
            runtime
                .disconnect()
                .await
                .map_err(stage("close attachment fixture bearer"))?;
        }
        for link in [sender, recipient, outsider] {
            link.runtime
                .disconnect()
                .await
                .map_err(stage("close media fixture account"))?;
        }
        Ok(
            serde_json::json!({"probe": "native-received-media", "group_id": group.id.to_string(),
            "files": receipts, "outsider_read_denied": 8, "synchronized_messages": 8, "access_changes": access_changes}),
        )
    }

    /// Uses a single authenticated file connection across two current group membership changes.
    async fn exercise_media_access_changes(
        input: &Input,
        sender: &Link,
        recipient: &Link,
        uploader: &FileProtocolClient,
        downloader: &FileProtocolClient,
        group: &ConversationRef,
        private_files: &[MediaReadback],
        original_group_files: &[MediaReadback],
    ) -> Result<serde_json::Value> {
        use mp_sdk_core::im::group_operations::{
            change_basic_group_membership, GroupMembershipChange,
        };

        let sender_id = sender.scope.account_user_id().context("sender missing")?;
        let reader_id = recipient
            .scope
            .account_user_id()
            .context("recipient missing")?;
        let account = AccountSession::with_transport(sender_id, sender.transport.clone());
        let staged_bytes = b"confirmed group upload awaiting a message";
        let (staged_id, staged_kind) = downloader
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: "private".into(),
                    filename: "staged-membership-boundary.bin".into(),
                    data: staged_bytes.to_vec(),
                    client_file_id: Uuid::now_v7().to_string(),
                    conversation: Some(group.clone()),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await?;
        let staged_uuid = Uuid::parse_str(&staged_id)?;
        ensure!(staged_kind == MediaType::File);
        let staged = MediaReadback {
            file_id: staged_id,
            size: staged_bytes.len() as i64,
            mime_type: "application/octet-stream".into(),
            digest: hex::encode(Sha256::digest(staged_bytes)),
        };

        change_basic_group_membership(
            sender.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            reader_id,
            GroupMembershipChange::Remove,
        )
        .await?;
        wait_for_membership_projection(recipient, group.id, reader_id, None).await?;
        for file in original_group_files {
            file.verify_unavailable(downloader).await?;
            file.verify(uploader).await?;
        }
        for file in private_files {
            file.verify(downloader).await?;
        }

        let recipient_account =
            AccountSession::with_transport(reader_id, recipient.transport.clone());
        let mut intent = mp_sdk_core::im::outbox::plain_attachment_envelope(
            group.clone(),
            staged_uuid,
            staged_kind,
            String::new(),
        )?;
        intent.random_id = 151_023;
        let direct = recipient_account
            .messages_send(MessagesSendRequest {
                envelopes: vec![intent],
                ..Default::default()
            })
            .await;
        ensure!(
            matches!(
                &direct,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "unexpected rejection for the removed sender's confirmed attachment: {direct:?}"
        );
        let outbox = NativeImOutbox::attach(
            &recipient.runtime,
            tokio::runtime::Handle::current(),
            input.storage_root.clone(),
            &["attachment-membership-denial"],
        )
        .await?;
        let staged_message = Uuid::now_v7();
        let missing_attachment = Uuid::now_v7();
        let private_message = Uuid::now_v7();
        let (lo, hi) = (sender_id.min(reader_id), sender_id.max(reader_id));
        let private = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: lo,
            user_hi: hi,
            ..Default::default()
        };
        outbox
            .queue_attachment(
                group.clone(),
                staged_message,
                staged_uuid,
                staged_kind,
                String::new(),
            )
            .await?;
        outbox
            .queue_attachment(
                private,
                missing_attachment,
                Uuid::new_v4(),
                MediaType::File,
                String::new(),
            )
            .await?;
        outbox
            .queue_text(
                &format!("dm:{lo}:{hi}"),
                private_message,
                "未获准的附件之后的私聊".into(),
            )
            .await?;
        ensure!(
            matches!(
                wait_for_outbox_result(&outbox, staged_message)
                    .await
                    .context("staged group attachment did not settle after removal")?,
                AppOutboxStatus::Rejected { code: 404 }
            ),
            "the removed sender's attachment was not rejected"
        );
        ensure!(
            matches!(
                wait_for_outbox_result(&outbox, missing_attachment)
                    .await
                    .context("missing private attachment did not settle")?,
                AppOutboxStatus::Rejected { code: 404 }
            ),
            "the unavailable private attachment was not rejected"
        );
        let AppOutboxStatus::Sent(private_receipt) =
            wait_for_outbox_result(&outbox, private_message).await?
        else {
            return Err(anyhow!(
                "the private message after the rejected attachment was not sent"
            ));
        };
        ensure!(private_receipt
            .key
            .as_ref()
            .is_some_and(|key| key.author_user_id == reader_id));
        staged.verify_unavailable(downloader).await?;
        staged.verify_unavailable(uploader).await?;

        let during_gap =
            send_membership_fixture_file(uploader, &account, group, 151_021, 34).await?;
        during_gap.verify_unavailable(downloader).await?;
        change_basic_group_membership(
            sender.transport.as_ref(),
            Uuid::new_v4(),
            group.id,
            reader_id,
            GroupMembershipChange::Invite,
        )
        .await?;
        wait_for_membership_projection(
            recipient,
            group.id,
            reader_id,
            Some(GroupMemberRole::Member),
        )
        .await?;
        for file in original_group_files {
            file.verify(downloader).await?;
        }
        during_gap.verify_unavailable(downloader).await?;
        outbox
            .queue_attachment(
                group.clone(),
                staged_message,
                staged_uuid,
                staged_kind,
                String::new(),
            )
            .await?;
        ensure!(
            matches!(
                outbox.status(staged_message).await?,
                Some(AppOutboxStatus::Rejected { code: 404 })
            ),
            "rejoining changed the terminal denial of the original upload"
        );
        staged.verify_unavailable(downloader).await?;
        let after_rejoin =
            send_membership_fixture_file(uploader, &account, group, 151_022, 256 * 1024 + 37)
                .await?;
        after_rejoin.verify(downloader).await?;
        Ok(
            serde_json::json!({"same_file_link":true, "denied_after_removal":original_group_files.len(),
            "sender_retained_access":original_group_files.len(), "private_retained_access":private_files.len(),
            "allowed_after_rejoin":original_group_files.len(), "membership_gap_denied":true,
            "after_rejoin_bytes":after_rejoin.size, "after_rejoin_sha256":after_rejoin.digest,
            "staged_file_id":staged.file_id, "staged_attachment_rejected":true, "unavailable_private_attachment_rejected":true,
            "private_send_after_denial":true,
            "original_denial_retained_after_rejoin":true}),
        )
    }

    /// Sends a deterministic ordinary group file and retains its expected byte digest for post-change reads.
    async fn send_membership_fixture_file(
        uploader: &FileProtocolClient,
        account: &AccountSession,
        group: &ConversationRef,
        random_id: i64,
        length: usize,
    ) -> Result<MediaReadback> {
        let bytes = (0..length)
            .map(|position| (position % 251) as u8)
            .collect::<Vec<_>>();
        let digest = hex::encode(Sha256::digest(&bytes));
        let (file_id, media) = uploader
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: "private".into(),
                    filename: "membership-boundary.bin".into(),
                    data: bytes,
                    client_file_id: Uuid::new_v4().to_string(),
                    conversation: Some(group.clone()),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await?;
        ensure!(media == MediaType::File, "unexpected group attachment kind");
        send_attachment(account, group, file_id.clone(), random_id).await?;
        Ok(MediaReadback {
            file_id,
            size: length as i64,
            mime_type: "application/octet-stream".into(),
            digest,
        })
    }

    /// Verifies object-store bytes on the production gateway's dedicated file connections.
    async fn exercise_attachment(input: &Input) -> Result<serde_json::Value> {
        let sender = connect(input, &input.identities[0]).await?;
        let recipient = connect(input, &input.identities[1]).await?;
        let sender_files = connect_attachment_file(input, &input.identities[0], &sender).await?;
        let recipient_files =
            connect_attachment_file(input, &input.identities[1], &recipient).await?;
        let uploader = FileProtocolClient::from_file_runtime(&sender_files);
        let downloader = FileProtocolClient::from_file_runtime(&recipient_files);
        let a = sender
            .scope
            .account_user_id()
            .context("authenticated uploader missing")?;
        let b = recipient
            .scope
            .account_user_id()
            .context("authenticated recipient missing")?;
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: a.min(b),
            user_hi: a.max(b),
            ..Default::default()
        };
        let mut bytes = Vec::with_capacity(256 * 1024);
        for block in 0..8192_u32 {
            bytes.extend_from_slice(&Sha256::digest(block.to_le_bytes()));
        }
        let (file_id, kind) = uploader
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: "private".into(),
                    filename: "native-fixture.bin".into(),
                    data: bytes.clone(),
                    conversation: Some(conversation.clone()),
                    client_file_id: input.operation.to_string(),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await
            .map_err(stage("attachment upload"))?;
        let account = AccountSession::with_transport(a, sender.transport.clone());
        verify_attachment_queue(
            input,
            &sender,
            &conversation,
            Uuid::parse_str(&file_id)?,
            kind,
        )
        .await?;
        let abandoned = uploader
            .upload(FileUploadRequest {
                bucket: "private".into(),
                filename: "native-abandoned.bin".into(),
                data: b"abandoned attachment fixture".to_vec(),
                conversation: Some(conversation.clone()),
                client_file_id: format!("{}-abandoned", input.operation),
                ..Default::default()
            })
            .await
            .map_err(stage("stage a second object without sending"))?;
        let full = FileDownloadRequest {
            file_id,
            bucket: Some("private".into()),
            ..Default::default()
        };
        let downloaded = downloader
            .download(full.clone())
            .await
            .map_err(stage("recipient full download"))?;
        ensure!(
            downloaded.data == bytes
                && downloaded.content_type.as_deref() == Some("application/octet-stream"),
            "received object bytes or MIME metadata differed"
        );
        let ranged = downloader
            .download(FileDownloadRequest {
                range_start: Some(5),
                range_end: Some(11),
                ..full.clone()
            })
            .await
            .map_err(stage("recipient range download"))?;
        ensure!(
            ranged.data == bytes[5..=11]
                && ranged.total_size == Some(bytes.len() as i64)
                && ranged.range_start == Some(5)
                && ranged.range_end == Some(11)
                && ranged.is_partial,
            "received range did not match the committed object"
        );
        sender_files
            .disconnect()
            .await
            .map_err(stage("close uploader file bearer"))?;
        let multipart =
            exercise_multipart(input, &sender, &account, &conversation, &downloader).await?;
        let direct = if let Some(storage_origin) = input.direct_storage_origin.as_ref() {
            Some(
                exercise_direct_upload(
                    input,
                    storage_origin,
                    &sender,
                    &account,
                    &conversation,
                    &downloader,
                )
                .await?,
            )
        } else {
            None
        };
        recipient_files
            .disconnect()
            .await
            .map_err(stage("close recipient file bearer"))?;
        sender
            .runtime
            .disconnect()
            .await
            .map_err(stage("close sender"))?;
        recipient
            .runtime
            .disconnect()
            .await
            .map_err(stage("close recipient"))?;
        Ok(serde_json::json!({
            "probe": "native-attachment-transfer",
            "bytes": bytes.len(),
            "sha256": hex::encode(Sha256::digest(downloaded.data)),
            "received_range": [5, 11],
            "committed_file_id": full.file_id,
            "abandoned_file_id": abandoned.file_id,
            "multipart": multipart,
            "direct": direct,
        }))
    }

    /// Verifies browser part PUTs, a replacement file link and authorized delivery through the real gateway.
    async fn exercise_direct_multipart(input: &Input) -> Result<serde_json::Value> {
        use mp_sdk_core::file_protocol_client::AttachmentMultipartCheckpoint;

        let storage = input
            .direct_storage_origin
            .as_ref()
            .context("missing storage origin")?;
        let browser = input
            .direct_browser_upload
            .as_ref()
            .context("missing browser callback")?;
        for url in [storage, browser] {
            ensure!(
                url.scheme() == "http" && url.host_str() == Some("127.0.0.1"),
                "loopback fixture required"
            );
        }
        let sender = connect(input, &input.identities[0]).await?;
        let recipient = connect(input, &input.identities[1]).await?;
        let a = sender.scope.account_user_id().context("sender scope")?;
        let b = recipient
            .scope
            .account_user_id()
            .context("recipient scope")?;
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: a.min(b),
            user_hi: a.max(b),
            ..Default::default()
        };
        let mut bytes = vec![0x37; 5 * 1024 * 1024 + 23];
        bytes[5 * 1024 * 1024..].fill(0x51);
        let intent = FileUploadRequest {
            bucket: "private".into(),
            filename: "browser-multipart.bin".into(),
            data: bytes.clone(),
            client_file_id: input.operation.to_string(),
            conversation: Some(conversation.clone()),
            ..Default::default()
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| anyhow!("fixture HTTP client unavailable"))?;
        let put = |grant: mp_sdk_core::file_protocol_client::AttachmentMultipartPut| {
            let http = &http;
            async move {
                let invalid = || RpcError::Network("browser part PUT fixture failed".into());
                let url = Url::parse(&grant.url).map_err(|_| invalid())?;
                if url.origin() != storage.origin() {
                    return Err(invalid());
                }
                let response = http
                    .post(browser.clone())
                    .json(&grant)
                    .send()
                    .await
                    .map_err(|_| invalid())?;
                if !response.status().is_success() {
                    return Err(invalid());
                }
                let receipt: serde_json::Value = response.json().await.map_err(|_| invalid())?;
                receipt
                    .get("etag")
                    .and_then(|value| value.as_str())
                    .map(str::to_owned)
                    .ok_or_else(invalid)
            }
        };
        let saved = std::cell::RefCell::new(None::<AttachmentMultipartCheckpoint>);
        let first = connect_attachment_file(input, &input.identities[0], &sender).await?;
        let first_client = FileProtocolClient::from_file_runtime(&first);
        let failed = first_client
            .upload_message_attachment_direct_multipart(
                intent.clone(),
                None,
                put,
                || false,
                |_| {},
                |state| *saved.borrow_mut() = Some(state.clone()),
            )
            .await;
        ensure!(
            matches!(
                failed,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Network(_),
                    ..
                })
            ),
            "browser interruption did not occur"
        );
        let checkpoint = saved.into_inner().context("missing multipart checkpoint")?;
        ensure!(
            checkpoint.etags.len() == 1,
            "the first browser receipt was not retained"
        );
        first
            .disconnect()
            .await
            .map_err(stage("close interrupted file connection"))?;
        let replacement = connect_attachment_file(input, &input.identities[0], &sender).await?;
        let client = FileProtocolClient::from_file_runtime(&replacement);
        let expected = checkpoint.file_id.clone();
        let (file_id, kind) = client
            .upload_message_attachment_direct_multipart(
                intent,
                Some(checkpoint),
                put,
                || false,
                |_| {},
                |_| {},
            )
            .await
            .map_err(stage("resume browser multipart upload"))?;
        ensure!(
            file_id == expected && kind == MediaType::File,
            "multipart retry changed the file reference"
        );
        let account = AccountSession::with_transport(a, sender.transport.clone());
        send_attachment(&account, &conversation, file_id.clone(), 160_001).await?;
        let receiver_file =
            connect_attachment_file(input, &input.identities[1], &recipient).await?;
        let received = FileProtocolClient::from_file_runtime(&receiver_file)
            .download_attachment(&file_id, bytes.len() as i64, "application/octet-stream")
            .await
            .map_err(stage("read committed multipart bytes"))?;
        ensure!(
            received == bytes,
            "authorized recipient did not receive the original bytes"
        );
        replacement
            .disconnect()
            .await
            .map_err(stage("close replacement file connection"))?;
        receiver_file
            .disconnect()
            .await
            .map_err(stage("close recipient file connection"))?;
        sender
            .runtime
            .disconnect()
            .await
            .map_err(stage("close multipart sender"))?;
        recipient
            .runtime
            .disconnect()
            .await
            .map_err(stage("close multipart recipient"))?;
        Ok(
            serde_json::json!({ "probe": "native-direct-multipart", "file_id": file_id,
            "bytes": received.len(), "sha256": hex::encode(Sha256::digest(received)), "first_receipt_reused": true }),
        )
    }

    /// Hands a WSS grant to the loopback Chromium fixture, then confirms the HTTP upload.
    async fn exercise_direct_upload(
        input: &Input,
        storage: &Url,
        sender: &Link,
        account: &AccountSession,
        conversation: &ConversationRef,
        downloader: &FileProtocolClient,
    ) -> Result<serde_json::Value> {
        ensure!(
            storage.scheme() == "http" && storage.host_str() == Some("127.0.0.1"),
            "only standalone loopback object storage is allowed"
        );
        let uploader = connect_attachment_file(input, &input.identities[0], sender).await?;
        let client = FileProtocolClient::from_file_runtime(&uploader);
        let bytes: Vec<_> = (0..10_001_u32)
            .flat_map(|block| Sha256::digest(block.to_le_bytes()))
            .collect();
        let digest = Sha256::digest(&bytes);
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(8))
            .build()
            .map_err(|_| anyhow!("direct upload HTTP client unavailable"))?;
        let browser = input
            .direct_browser_upload
            .as_ref()
            .context("browser upload fixture required")?;
        ensure!(
            browser.scheme() == "http" && browser.host_str() == Some("127.0.0.1"),
            "only loopback browser fixture is allowed"
        );
        let intent = FileUploadRequest {
            bucket: "private".into(),
            filename: "native-direct.bin".into(),
            data: bytes.clone(),
            client_file_id: format!("{}-direct", input.operation),
            conversation: Some(conversation.clone()),
            ..Default::default()
        };
        let first_id = std::cell::RefCell::new(None);
        let lost = client
            .upload_message_attachment_direct(
                intent.clone(),
                |grant| {
                    first_id.replace(Some(grant.file_id.clone()));
                    async {
                        put_fixture_in_browser(&http, browser, storage, grant).await?;
                        Err(RpcError::Network("fixture dropped the PUT receipt".into()))
                    }
                },
                || false,
                |_| {},
            )
            .await;
        ensure!(
            matches!(lost, Err(RpcError { diagnostic: SdkErrorKind::Network(reason), .. }) if reason == "fixture dropped the PUT receipt"),
            "first PUT did not reach the lost-receipt checkpoint"
        );
        let (file_id, kind) = client
            .upload_message_attachment_direct(
                intent,
                |grant| put_fixture_in_browser(&http, browser, storage, grant),
                || false,
                |_| {},
            )
            .await
            .map_err(stage(
                "confirm original direct attachment after lost PUT receipt",
            ))?;
        ensure!(
            first_id.into_inner().as_deref() == Some(&file_id) && kind == MediaType::File,
            "direct upload retry changed its confirmed file ID or media type"
        );
        send_attachment(account, conversation, file_id.clone(), 150_001).await?;
        let received = downloader
            .download_attachment(&file_id, bytes.len() as i64, "application/octet-stream")
            .await
            .map_err(stage("read direct attachment ranges"))?;
        ensure!(bytes == received, "direct object bytes changed");
        uploader
            .disconnect()
            .await
            .map_err(stage("close direct upload bearer"))?;
        Ok(
            serde_json::json!({"file_id": file_id, "bytes": bytes.len(), "sha256": hex::encode(digest), "client": "browser-cross-origin"}),
        )
    }

    /// Sends the gateway grant to the real browser's loopback test callback.
    async fn put_fixture_in_browser(
        http: &reqwest::Client,
        browser: &Url,
        storage: &Url,
        grant: FilePresignedUploadResponse,
    ) -> RpcResult<Option<String>> {
        let invalid = || RpcError::Network("browser PUT fixture was unavailable".into());
        let url = Url::parse(&grant.upload_url).map_err(|_| invalid())?;
        if url.origin() != storage.origin() {
            return Err(invalid());
        }
        let response = http
            .post(browser.clone())
            .json(&serde_json::json!({
                "fileId": grant.file_id,
                "url": grant.upload_url,
                "method": grant.method,
                "expiresAt": grant.expires_at,
                "headers": grant.required_headers,
            }))
            .send()
            .await
            .map_err(|_| invalid())?;
        if !response.status().is_success() {
            return Err(invalid());
        }
        let receipt: serde_json::Value = response.json().await.map_err(|_| invalid())?;
        match receipt.get("etag") {
            Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::String(etag)) => Ok(Some(etag.clone())),
            _ => Err(invalid()),
        }
    }

    /// Uploads one chunk, replaces the file bearer, then retries and completes through a new connection.
    async fn exercise_multipart(
        input: &Input,
        sender: &Link,
        account: &AccountSession,
        conversation: &ConversationRef,
        downloader: &FileProtocolClient,
    ) -> Result<serde_json::Value> {
        let identity = &input.identities[0];
        let bucket = "private";
        let bytes: Vec<_> = (0..16_385_u32)
            .flat_map(|block| Sha256::digest(block.to_le_bytes()))
            .collect();
        let digest = Sha256::digest(&bytes);
        let intent = FileMultipartInitRequest {
            bucket: bucket.into(),
            filename: "native-multipart.bin".into(),
            size: bytes.len() as i64,
            client_file_id: format!("{}-multipart", input.operation),
            conversation: Some(conversation.clone()),
            sha256: Some(digest.to_vec()),
            ..Default::default()
        };
        let first = connect_attachment_file(input, identity, sender).await?;
        let client = FileProtocolClient::from_file_runtime(&first);
        let session = client
            .multipart_init(intent.clone())
            .await
            .map_err(stage("begin multipart"))?;
        let chunk_size = usize::try_from(session.part_size)?;
        ensure!(
            chunk_size == 256 * 1024 && session.total_parts == 3,
            "unexpected multipart plan"
        );
        let upload_part = |index: usize, bytes: &[u8]| FileMultipartUploadPartRequest {
            file_id: session.file_id.clone(),
            upload_id: session.upload_id.clone(),
            part_number: index as i32 + 1,
            part_data: bytes.to_vec(),
        };
        let receipt = client
            .multipart_upload_part(upload_part(0, &bytes[..chunk_size]))
            .await
            .map_err(stage("upload first multipart chunk"))?;
        first
            .disconnect()
            .await
            .map_err(stage("disconnect first multipart bearer"))?;

        let resumed = connect_attachment_file(input, identity, sender).await?;
        let client = FileProtocolClient::from_file_runtime(&resumed);
        ensure!(
            client
                .multipart_init(intent)
                .await
                .map_err(stage("resume multipart"))?
                == session,
            "multipart handle changed"
        );
        ensure!(
            client
                .multipart_upload_part(upload_part(0, &bytes[..chunk_size]))
                .await
                .map_err(stage("check first part after reconnect"))?
                == receipt,
            "first chunk receipt changed after reconnect"
        );
        let (file_id, kind) = client
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: bucket.into(),
                    filename: "native-multipart.bin".into(),
                    data: bytes.clone(),
                    conversation: Some(conversation.clone()),
                    client_file_id: format!("{}-multipart", input.operation),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await
            .map_err(stage("resume proxy attachment through SDK"))?;
        ensure!(
            file_id == session.file_id && kind == MediaType::File,
            "multipart receipt changed"
        );
        send_attachment(account, conversation, file_id.clone(), 149_001).await?;
        let recovered = downloader
            .download_attachment(&file_id, bytes.len() as i64, "application/octet-stream")
            .await
            .map_err(stage("read multipart attachment ranges"))?;
        ensure!(
            Sha256::digest(&recovered) == digest,
            "complete multipart digest changed"
        );
        resumed
            .disconnect()
            .await
            .map_err(stage("close resumed multipart bearer"))?;
        Ok(
            serde_json::json!({"file_id": file_id, "bytes": bytes.len(), "sha256": hex::encode(digest), "parts": session.total_parts}),
        )
    }

    /// Verifies durable deduplication after an account reopens its native outbox.
    async fn verify_attachment_queue(
        input: &Input,
        sender: &Link,
        conversation: &ConversationRef,
        file_id: Uuid,
        kind: MediaType,
    ) -> Result<()> {
        let message_id = Uuid::now_v7();
        let reopen = || {
            NativeImOutbox::attach(
                &sender.runtime,
                tokio::runtime::Handle::current(),
                input.storage_root.clone(),
                &["attachment-send"],
            )
        };
        let queue = reopen().await?;
        queue
            .queue_attachment(
                conversation.clone(),
                message_id,
                file_id,
                kind,
                String::new(),
            )
            .await?;
        let receipt = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                match queue.status(message_id).await? {
                    Some(AppOutboxStatus::Sent(receipt)) => return Ok::<_, anyhow::Error>(receipt),
                    Some(AppOutboxStatus::Rejected { code }) => {
                        return Err(anyhow!("attachment rejected ({code})"))
                    }
                    _ => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        })
        .await??;
        drop(queue);
        let reopened = reopen().await?;
        reopened
            .queue_attachment(
                conversation.clone(),
                message_id,
                file_id,
                kind,
                String::new(),
            )
            .await?;
        ensure!(
            matches!(reopened.status(message_id).await?, Some(AppOutboxStatus::Sent(original)) if original == receipt),
            "attachment retry changed its receipt"
        );
        ensure!(
            reopened
                .queue_attachment(
                    conversation.clone(),
                    message_id,
                    file_id,
                    kind,
                    "different".into()
                )
                .await
                .is_err(),
            "attachment retry accepted changed content"
        );
        Ok(())
    }

    /// Commits one confirmed file reference through the account messages connection.
    async fn send_attachment(
        account: &AccountSession,
        conversation: &ConversationRef,
        file_id: String,
        random_id: i64,
    ) -> Result<()> {
        send_media_attachment(
            account,
            conversation,
            file_id,
            MediaType::File,
            String::new(),
            random_id,
        )
        .await
    }

    /// Submits a canonical message whose media metadata is filled by the independent gateway.
    async fn send_media_attachment(
        account: &AccountSession,
        conversation: &ConversationRef,
        file_id: String,
        kind: MediaType,
        caption: String,
        random_id: i64,
    ) -> Result<()> {
        let sent = account
            .messages_send(MessagesSendRequest {
                envelopes: vec![MessageEnvelope {
                    version: 1,
                    conversation: Some(conversation.clone()),
                    random_id,
                    payload: Some(message_envelope::Payload::Plain(MessageContent {
                        kind: Some(message_content::Kind::Media(MediaContent {
                            r#type: kind as i32,
                            caption,
                            file: Some(FileRef {
                                file_id,
                                ..Default::default()
                            }),
                            ..Default::default()
                        })),
                        ..Default::default()
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .await
            .map_err(stage("attachment message commit"))?;
        ensure!(
            sent.results.len() == 1,
            "expected one attachment message receipt"
        );
        Ok(())
    }

    /// Uses the existing device credential exchange on a separate without-updates file bearer.
    async fn connect_attachment_file(
        input: &Input,
        identity: &Identity,
        normal: &Link,
    ) -> Result<FileProtocolRuntime> {
        let noise = key(&identity.noise_key)?;
        let signer = DeviceProof(SigningKey::from_bytes(&*key(&identity.signing_seed)?));
        ImCredentialProvider::new(&input.auth_proxy)
            .map_err(stage("file credential provider"))?
            .with_expected_gateway(input.gateway.clone())
            .map_err(stage("file gateway pin"))?
            .connect_file(
                &input.app_ref,
                &identity.device_session,
                &noise,
                &signer,
                &normal.runtime,
            )
            .await
            .map_err(stage("authenticate file connection"))
    }

    /// Sends fixture text through the normal sender and returns the exact conversation sequence.
    async fn send_history_text(
        sender: &AccountSession,
        conversation: &ConversationRef,
        random_id: i64,
        body: &str,
    ) -> Result<i64> {
        let response = sender
            .messages_send(history_text_request(conversation, random_id, body))
            .await
            .map_err(stage("send fixture text"))?;
        let [receipt] = response.results.as_slice() else {
            return Err(anyhow!("expected one fixture send receipt"));
        };
        let key = receipt
            .key
            .as_ref()
            .context("missing fixture message key")?;
        ensure!(
            key.random_id == random_id && key.conv_seq > 0,
            "unexpected fixture message key"
        );
        Ok(key.conv_seq)
    }

    /// Builds the normal canonical text request used by the history and authorization probes.
    fn history_text_request(
        conversation: &ConversationRef,
        random_id: i64,
        body: &str,
    ) -> MessagesSendRequest {
        MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                conversation: Some(conversation.clone()),
                random_id,
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text: body.into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Reads authorized group positions while the account may be processing a membership event.
    async fn history_positions(
        link: &Link,
        request: MessagesGetHistoryRequest,
    ) -> RpcResult<Vec<i64>> {
        for _ in 0..3 {
            match link.updates.get_envelope_history(request.clone()).await {
                Err(RpcError {
                    diagnostic: SdkErrorKind::OperationCancelled,
                    ..
                }) => continue,
                Err(error) => return Err(error),
                Ok(page) => {
                    return page
                        .messages
                        .into_iter()
                        .map(|message| {
                            message.key.map(|key| key.conv_seq).ok_or_else(|| {
                                RpcError::Serialization("group history has no message key".into())
                            })
                        })
                        .collect();
                }
            }
        }
        Err(RpcError::operation_cancelled())
    }

    /// Observes only arrived SDK projections while the main transport receives push or difference.
    async fn wait_for_group_positions(link: &Link, id: i64, expected: &[i64]) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let observed: Vec<_> = link
                    .updates
                    .get_local_messages_backward(2, id, i64::MAX, 10)
                    .await
                    .map_err(stage("local group timeline"))?
                    .iter()
                    .map(|message| message.message_id)
                    .collect();
                if observed == expected {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("group timeline did not converge")?
    }

    /// Verifies scoped private search, exact pagination and read-only account state on real WSS.
    async fn exercise_private_message_search(input: &Input) -> Result<serde_json::Value> {
        let mut links = Vec::new();
        for identity in &input.identities {
            links.push(connect(input, identity).await?);
        }
        let accounts: Vec<_> = links
            .iter()
            .map(|link| {
                let id = link
                    .scope
                    .account_user_id()
                    .context("missing search fixture account")?;
                Ok(AccountSession::with_transport(id, link.transport.clone()))
            })
            .collect::<Result<_>>()?;
        let [owner, peer, outsider] = accounts.as_slice() else {
            return Err(anyhow!("three search accounts required"));
        };
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: owner.user_id(),
            user_hi: peer.user_id(),
            ..Default::default()
        };
        let other = ConversationRef {
            user_hi: outsider.user_id(),
            ..conversation.clone()
        };
        let earlier = send_history_text(owner, &conversation, 711, "关键词 % MiXeD 较早").await?;
        send_history_text(owner, &conversation, 712, "关键词 MiXeD 普通文本").await?;
        let later = send_history_text(peer, &conversation, 713, "关键词 % MIXED 较新").await?;
        send_history_text(owner, &other, 714, "关键词 % MIXED 其他会话").await?;
        ensure!(
            earlier > 9_007_199_254_740_992 && later > earlier,
            "fixture did not use full-width sequences"
        );
        let baseline = account_positions(peer).await?;
        let query = "  % mixed  ";
        let first = peer
            .search_wire2_messages(conversation.clone(), query.into(), 0, 1)
            .await?;
        ensure!(
            search_sequences(&first)? == [later] && first.next_before_conv_seq == later,
            "first match or cursor did not preserve its full sequence"
        );
        let next = peer
            .search_wire2_messages(
                conversation.clone(),
                query.into(),
                first.next_before_conv_seq,
                1,
            )
            .await?;
        ensure!(
            search_sequences(&next)? == [earlier] && next.next_before_conv_seq == 0,
            "the next search leaked another dialog, matched a wildcard or repeated a message"
        );
        ensure!(
            matches!(
                outsider
                    .search_wire2_messages(conversation, query.into(), 0, 1)
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 403, .. },
                    ..
                })
            ),
            "outsider could search the private conversation"
        );
        ensure!(
            account_positions(peer).await? == baseline,
            "search advanced durable account positions"
        );
        for link in links {
            link.runtime
                .disconnect()
                .await
                .map_err(stage("close search fixture bearer"))?;
        }
        Ok(
            serde_json::json!({"probe":"native-private-message-search", "earlier":earlier.to_string(),
            "later":later.to_string(), "outsider_denied":true, "positions_unchanged":true}),
        )
    }

    /// Reads the exact cursor for each match in the authenticated search receipt.
    fn search_sequences(page: &im_protocol::protocol::MessagesSearchResponse) -> Result<Vec<i64>> {
        page.messages
            .iter()
            .map(|message| Ok(message.key.as_ref().context("missing match key")?.conv_seq))
            .collect()
    }

    /// Builds the supported canonical peer selector for the existing manual unread RPC.
    async fn set_manual_unread(
        session: &AccountSession,
        peer_type: i32,
        id: i64,
        unread: bool,
    ) -> RpcResult<bool> {
        use im_protocol::protocol::{input_peer, InputPeer, InputPeerChatCtor, InputPeerUserCtor};
        let kind = match peer_type {
            1 => input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: id,
                access_hash: 0,
                app_id: None,
            }),
            2 => input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                chat_id: id,
                app_id: None,
            }),
            _ => {
                return Err(RpcError::InternalError(
                    "unsupported unread fixture peer".into(),
                ))
            }
        };
        session
            .messages_mark_dialog_unread_for_peer(InputPeer { kind: Some(kind) }, unread)
            .await
    }

    /// Waits for the SDK to project an account mark without forcing a refresh from the server.
    async fn wait_for_unread(
        link: &Link,
        peer_type: i32,
        id: i64,
        unread: bool,
    ) -> Result<(i32, i64, i64)> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if let Some(dialog) = link.updates.get_dialog(peer_type, id).await? {
                    if dialog.is_unread_mark == unread {
                        return Ok::<_, RpcError>((
                            dialog.unread_count,
                            dialog.read_inbox_max,
                            dialog.read_outbox_max,
                        ));
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("manual unread did not arrive in the dialog cache")?
        .map_err(Into::into)
    }

    /// Verifies the owner's manual mark across devices, retries and a disconnected observer.
    async fn exercise_dialog_unread(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::{input_peer, InputPeer, InputPeerUserCtor};
        let observer_identity = input
            .cold_device
            .as_ref()
            .context("second owner device required")?;
        let owner = connect(input, &input.identities[0]).await?;
        let peer = connect(input, &input.identities[1]).await?;
        let outsider = connect(input, &input.identities[2]).await?;
        let observer = connect(input, observer_identity).await?;
        let owner_id = owner.scope.account_user_id().context("missing owner")?;
        let peer_id = peer.scope.account_user_id().context("missing peer")?;
        let outsider_id = outsider
            .scope
            .account_user_id()
            .context("missing outsider")?;
        ensure!(
            observer.scope.account_user_id() == Some(owner_id),
            "observer must be another owner device"
        );
        let actor = AccountSession::with_transport(owner_id, owner.transport.clone());
        let other = AccountSession::with_transport(peer_id, peer.transport.clone());
        let unrelated = AccountSession::with_transport(outsider_id, outsider.transport.clone());
        let conversation = ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: owner_id.min(peer_id),
            user_hi: owner_id.max(peer_id),
            ..Default::default()
        };
        send_history_text(&other, &conversation, 715, "独立未读标记验收").await?;
        let before = wait_for_unread(&observer, 1, peer_id, false).await?;
        ensure!(
            before.0 == 1,
            "fixture requires an existing numeric unread count"
        );
        let owner_state = account_positions(&actor).await?;
        let peer_state = account_positions(&other).await?;
        let foreign_app = if owner.scope.app_id == 1 { 2 } else { 1 };
        let foreign = InputPeer {
            kind: Some(input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                user_id: peer_id,
                access_hash: 0,
                app_id: Some(foreign_app),
            })),
        };
        ensure!(
            matches!(
                actor
                    .messages_mark_dialog_unread_for_peer(foreign, true)
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 403, .. },
                    ..
                })
            ),
            "unread accepted a foreign app selector"
        );
        ensure!(
            set_manual_unread(&actor, 1, peer_id, true).await?,
            "mark failed"
        );
        ensure!(
            wait_for_unread(&observer, 1, peer_id, true).await? == before,
            "mark changed read positions or count"
        );
        let marked = account_positions(&actor).await?;
        ensure!(
            marked == (owner_state.0, owner_state.1, owner_state.2 + 1),
            "mark changed unexpected account positions"
        );
        ensure!(
            set_manual_unread(&actor, 1, peer_id, true).await?,
            "repeat mark failed"
        );
        ensure!(
            account_positions(&actor).await? == marked,
            "repeat mark allocated another SEQ"
        );
        ensure!(
            matches!(
                set_manual_unread(&unrelated, 1, peer_id, true).await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "outsider set a mark without a conversation"
        );
        observer.runtime.disconnect().await?;
        drop(observer);
        ensure!(
            set_manual_unread(&actor, 1, peer_id, false).await?,
            "clear failed"
        );
        let observer = connect(input, observer_identity).await?;
        ensure!(
            wait_for_unread(&observer, 1, peer_id, false).await? == before,
            "offline clear changed read positions or count"
        );
        ensure!(
            set_manual_unread(&actor, 1, peer_id, true).await?,
            "restore mark failed"
        );
        wait_for_unread(&observer, 1, peer_id, true).await?;
        wait_for_unread(&peer, 1, owner_id, false).await?;
        ensure!(
            account_positions(&other).await? == peer_state,
            "mark changed the other account"
        );
        let legacy = ConversationRef {
            user_lo: owner_id.min(outsider_id),
            user_hi: owner_id.max(outsider_id),
            ..conversation
        };
        send_history_text(&actor, &legacy, 716, "旧未读标记验收").await?;
        for link in [observer, owner, peer, outsider] {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-dialog-unread", "live_second_device":true,
            "offline_clear_recovered":true, "duplicate_seq_unchanged":true, "count_and_read_positions_unchanged":true,
            "outsider_denied":true, "other_account_unchanged":true, "foreign_app_denied":true}),
        )
    }

    /// Constructs exact canonical private coordinates for the acceptance accounts.
    fn forward_dm(a: i64, b: i64) -> ConversationRef {
        ConversationRef {
            kind: ConversationKind::Dm as i32,
            user_lo: a.min(b),
            user_hi: a.max(b),
            ..Default::default()
        }
    }

    /// Uses the common durable SDK envelope shape and submits it through the real typed send RPC.
    fn forward_intent(
        from: &ConversationRef,
        to: &ConversationRef,
        source: &im_protocol::protocol::MessageKey,
        random: i64,
        drop_author: bool,
        drop_caption: bool,
    ) -> Result<MessagesSendRequest> {
        let mut envelope = mp_sdk_core::im::outbox::plain_forward_envelope(
            to.clone(),
            from.clone(),
            source.clone(),
            drop_author,
            drop_caption,
        )?;
        envelope.random_id = random;
        Ok(MessagesSendRequest {
            envelopes: vec![envelope],
            ..Default::default()
        })
    }

    /// Reads the exact forwarded destination row through the authenticated history contract.
    async fn forward_history(
        account: &AccountSession,
        target: &ConversationRef,
        random: i64,
    ) -> Result<im_protocol::protocol::StoredMessage> {
        let page = account
            .messages_get_history(MessagesGetHistoryRequest {
                conversation: Some(target.clone()),
                limit: 20,
                ..Default::default()
            })
            .await?;
        page.messages
            .into_iter()
            .find(|row| row.key.as_ref().is_some_and(|key| key.random_id == random))
            .context("forward fixture message missing from history")
    }

    /// Creates one canonical, author-owned operation independently of the original random ID.
    fn text_edit_intent(
        conversation: &ConversationRef,
        key: im_protocol::protocol::MessageKey,
        random_id: i64,
        value: &str,
    ) -> MessagesSendRequest {
        use im_protocol::protocol::{
            message_content, message_envelope, EditContent, MessageContent, MessageEnvelope,
            MessageRelation, RelationKind, TextContent,
        };

        MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                conversation: Some(conversation.clone()),
                random_id,
                relation: Some(MessageRelation {
                    kind: RelationKind::Edit as i32,
                    target: Some(key),
                }),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Edit(Box::new(EditContent {
                        content: Some(Box::new(MessageContent {
                            kind: Some(message_content::Kind::Text(TextContent {
                                text: value.into(),
                                ..Default::default()
                            })),
                            ..Default::default()
                        })),
                    }))),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Exercises exact edit authorization, idempotency and history convergence against a real gateway.
    async fn exercise_text_edit(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::message_content;

        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let a = alice
            .scope
            .account_user_id()
            .context("missing message author")?;
        let b = bob
            .scope
            .account_user_id()
            .context("missing message recipient")?;
        let author = AccountSession::with_transport(a, alice.transport.clone());
        let recipient = AccountSession::with_transport(b, bob.transport.clone());
        let direct = forward_dm(a, b);
        let seq = send_history_text(&author, &direct, 991, "编辑验收原文").await?;
        ensure!(seq > 9_007_199_254_740_992);
        let original = forward_history(&recipient, &direct, 991).await?;
        let key = original.key.clone().context("missing original key")?;
        let recipient_before = account_positions(&recipient).await?;
        ensure!(matches!(
            recipient
                .messages_send(text_edit_intent(
                    &direct,
                    key.clone(),
                    992,
                    "拒绝非作者修改"
                ))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        let mut wrong_key = key.clone();
        wrong_key.random_id += 1;
        ensure!(matches!(
            author
                .messages_send(text_edit_intent(
                    &direct,
                    wrong_key,
                    992,
                    "拒绝错误原消息标识"
                ))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(account_positions(&recipient).await? == recipient_before);
        let intent = text_edit_intent(&direct, key.clone(), 992, "编辑验收新版");
        let first = author
            .messages_send(intent.clone())
            .await
            .map_err(stage("commit text edit"))?;
        let duplicate = author
            .messages_send(intent)
            .await
            .map_err(stage("replay text edit"))?;
        ensure!(
            duplicate.results[0].duplicate
                && duplicate.results[0].key == first.results[0].key
                && duplicate.results[0].pts == first.results[0].pts
        );
        ensure!(matches!(
            author
                .messages_send(text_edit_intent(&direct, key.clone(), 992, "换内容重试"))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 409, .. },
                ..
            })
        ));
        let search_new = recipient
            .search_wire2_messages(direct.clone(), "验收新版".into(), 0, 25)
            .await?;
        let search_old = recipient
            .search_wire2_messages(direct.clone(), "验收原文".into(), 0, 25)
            .await?;
        ensure!(search_sequences(&search_new)? == [seq] && search_old.messages.is_empty());
        let edited = forward_history(&recipient, &direct, 991).await?;
        ensure!(
            edited.key == original.key
                && edited.date_ms == original.date_ms
                && edited.envelope == original.envelope
        );
        let annotations = edited
            .annotations
            .context("missing committed edit revision")?;
        ensure!(
            annotations.revision == 1
                && annotations.as_of_conv_seq == seq + 1
                && matches!(annotations.edited_content.and_then(|body| body.kind),
                Some(message_content::Kind::Text(body)) if body.text == "编辑验收新版")
        );
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if bob
                    .updates
                    .get_local_messages_backward(1, a, i64::MAX, 20)
                    .await?
                    .iter()
                    .any(|message| {
                        message.message_id == seq
                            && message.message_text.as_deref() == Some("编辑验收新版")
                    })
                {
                    return Ok::<(), RpcError>(());
                }
                tokio::time::sleep(Duration::from_millis(35)).await;
            }
        })
        .await
        .context("online SDK did not synchronize the edited body")??;
        let following = send_history_text(&author, &direct, 993, "编辑后新消息").await?;
        ensure!(following == seq + 2);
        send_history_text(&author, &direct, 994, "编辑发件箱原文").await?;
        let durable_target = forward_history(&recipient, &direct, 994)
            .await?
            .key
            .context("missing durable edit key")?;
        verify_text_edit_queue(input, &alice, &recipient, &direct, durable_target).await?;
        Ok(
            serde_json::json!({ "probe": "native-text-edit", "non_author_denied": true,
            "incorrect_key_denied": true, "retry_idempotent": true, "changed_retry_rejected": true,
            "history_retains_the_original_key": true, "live_reader_converged": true, "durable_edit_replayed": true }),
        )
    }

    /// Queues an edit offline and proves its original intent and receipt survive a scoped reopen.
    async fn verify_text_edit_queue(
        input: &Input,
        sender: &Link,
        reader: &AccountSession,
        conversation: &ConversationRef,
        target: im_protocol::protocol::MessageKey,
    ) -> Result<()> {
        use im_protocol::protocol::message_content;

        let id = Uuid::now_v7();
        let open = |runtime: &mp_sdk_core::im_protocol_adapter::ProtocolClientRuntime| {
            let runtime = runtime.clone();
            async move {
                NativeImOutbox::attach(
                    &runtime,
                    tokio::runtime::Handle::current(),
                    input.storage_root.clone(),
                    &["native-text-edit"],
                )
                .await
            }
        };
        let queue = open(&sender.runtime).await?;
        sender.runtime.disconnect().await?;
        let text = "离线编辑已送达";
        queue
            .queue_text_edit(conversation.clone(), id, target.clone(), text.into())
            .await?;
        ensure!(matches!(
            queue.status(id).await?,
            Some(AppOutboxStatus::Queued)
        ));
        drop(queue);

        let reconnected = connect(input, &input.identities[0]).await?;
        ensure!(
            sender.scope == reconnected.scope,
            "queued edit moved to a different scope"
        );
        let reopened = open(&reconnected.runtime).await?;
        let receipt = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                match reopened.status(id).await? {
                    Some(AppOutboxStatus::Sent(value)) => return Ok::<_, anyhow::Error>(value),
                    Some(AppOutboxStatus::Rejected { code }) => {
                        return Err(anyhow!("queued edit rejected ({code})"))
                    }
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .context("queued edit did not replay")??;
        reopened
            .queue_text_edit(conversation.clone(), id, target.clone(), text.into())
            .await?;
        ensure!(
            matches!(reopened.status(id).await?, Some(AppOutboxStatus::Sent(value)) if value == receipt)
        );
        ensure!(reopened
            .queue_text_edit(
                conversation.clone(),
                id,
                target.clone(),
                "同一操作改写".into()
            )
            .await
            .is_err());
        let row = forward_history(reader, conversation, target.random_id).await?;
        ensure!(row.key == Some(target));
        let annotations = row
            .annotations
            .context("queued edit did not reach history")?;
        ensure!(
            annotations.revision == 1
                && matches!(annotations.edited_content.and_then(|body| body.kind),
            Some(message_content::Kind::Text(body)) if body.text == text)
        );
        reconnected.runtime.disconnect().await?;
        Ok(())
    }

    /// Builds the reference-only canonical withdrawal request used by the acceptance probes.
    fn retraction_intent(
        conversation: &ConversationRef,
        target: im_protocol::protocol::MessageKey,
        random_id: i64,
    ) -> MessagesSendRequest {
        use im_protocol::protocol::{DeleteContent, MessageRelation, RelationKind};
        MessagesSendRequest {
            envelopes: vec![MessageEnvelope {
                version: 1,
                conversation: Some(conversation.clone()),
                random_id,
                relation: Some(MessageRelation {
                    kind: RelationKind::Delete as i32,
                    target: Some(target),
                }),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Delete(DeleteContent {})),
                    ..Default::default()
                })),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// Observes a row through the live native account cache rather than through a fresh history RPC.
    async fn wait_for_retraction_text(
        link: &Link,
        peer: i64,
        sequence: i64,
        expected: &str,
    ) -> Result<()> {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if link
                    .updates
                    .get_local_messages_backward(1, peer, i64::MAX, 20)
                    .await?
                    .iter()
                    .any(|message| {
                        message.message_id == sequence
                            && message.message_text.as_deref() == Some(expected)
                    })
                {
                    return Ok::<(), RpcError>(());
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("live retraction projection did not converge")??;
        Ok(())
    }

    /// Validates PTS redaction, private author ownership, idempotency and shared-file lifetime.
    async fn exercise_retraction(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::{
            protocol::{uk_update, updates_difference, UpdatesGetDifferenceRequest},
            wire2::retraction::withdrawal_position,
        };
        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let carol = connect(input, &input.identities[2]).await?;
        let (a, b, c) = (
            alice.scope.account_user_id().unwrap(),
            bob.scope.account_user_id().unwrap(),
            carol.scope.account_user_id().unwrap(),
        );
        let author = AccountSession::with_transport(a, alice.transport.clone());
        let recipient = AccountSession::with_transport(b, bob.transport.clone());
        let independent = AccountSession::with_transport(c, carol.transport.clone());
        let direct = forward_dm(a, b);
        let destination = forward_dm(b, c);
        let before = recipient
            .updates_get_state()
            .await?
            .sync_state
            .context("missing retraction baseline")?;
        let origin = "仅用于验收的待撤回正文";
        let seq = send_history_text(&author, &direct, 881, origin).await?;
        ensure!(seq > 9_007_199_254_740_992);
        wait_for_retraction_text(&bob, a, seq, origin).await?;
        let original = forward_history(&recipient, &direct, 881).await?;
        let key = original.key.clone().context("missing withdrawal target")?;
        ensure!(matches!(
            recipient
                .messages_send(retraction_intent(&direct, key.clone(), 882))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 403, .. },
                ..
            })
        ));
        let mut wrong = key.clone();
        wrong.random_id += 17;
        ensure!(matches!(
            author
                .messages_send(retraction_intent(&direct, wrong, 882))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        let retract = retraction_intent(&direct, key.clone(), 882);
        let first = author
            .messages_send(retract.clone())
            .await
            .map_err(stage("commit withdrawal"))?;
        let replay = author.messages_send(retract).await?;
        ensure!(
            replay.results[0].duplicate
                && first.results[0].key == replay.results[0].key
                && first.results[0].pts == replay.results[0].pts
        );
        ensure!(matches!(
            author
                .messages_send(retraction_intent(&direct, key.clone(), 883))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 409, .. },
                ..
            })
        ));
        let withdrawn = forward_history(&recipient, &direct, 881).await?;
        ensure!(
            withdrawal_position(&withdrawn) == Some(seq + 1)
                && withdrawn.key == original.key
                && withdrawn.date_ms == original.date_ms
        );
        wait_for_retraction_text(&bob, a, seq, "消息已撤回").await?;
        ensure!(recipient
            .search_wire2_messages(direct.clone(), origin.into(), 0, 25)
            .await?
            .messages
            .is_empty());
        ensure!(recipient
            .search_wire2_messages(direct.clone(), "消息已撤回".into(), 0, 25)
            .await?
            .messages
            .is_empty());
        ensure!(matches!(
            author
                .messages_send(text_edit_intent(&direct, key.clone(), 895, "恢复旧正文"))
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        ensure!(matches!(
            recipient
                .messages_send(forward_intent(
                    &direct,
                    &destination,
                    &key,
                    894,
                    false,
                    false
                )?)
                .await,
            Err(RpcError {
                diagnostic: SdkErrorKind::Api { code: 404, .. },
                ..
            })
        ));
        let difference = recipient
            .updates_get_difference(UpdatesGetDifferenceRequest {
                from_state: Some(before),
                ..Default::default()
            })
            .await?;
        let encoded = difference.encode_to_vec();
        ensure!(
            !encoded
                .windows(origin.len())
                .any(|window| window == origin.as_bytes()),
            "retained difference still disclosed the withdrawn text"
        );
        let Some(updates_difference::Kind::UpdatesDifference(page)) =
            difference.result.and_then(|result| result.kind)
        else {
            return Err(anyhow!("expected one complete difference page"));
        };
        let affected: Vec<_> = page
            .other_updates
            .iter()
            .filter_map(|update| {
                let uk_update::Kind::UpdateMessage(update) = update.kind.as_ref()? else {
                    return None;
                };
                update
                    .message
                    .as_ref()
                    .filter(|message| message.key.as_ref() == Some(&key))
            })
            .collect();
        ensure!(
            affected.len() == 2
                && affected
                    .iter()
                    .all(|message| withdrawal_position(message) == Some(seq + 1)),
            "original send and withdrawal must both replay as safe replacements"
        );

        let alice_files = connect_attachment_file(input, &input.identities[0], &alice).await?;
        let bob_files = connect_attachment_file(input, &input.identities[1], &bob).await?;
        let carol_files = connect_attachment_file(input, &input.identities[2], &carol).await?;
        let uploader = FileProtocolClient::from_file_runtime(&alice_files);
        let original_reader = FileProtocolClient::from_file_runtime(&bob_files);
        let copied_reader = FileProtocolClient::from_file_runtime(&carol_files);
        let data = vec![4_u8, 9, 118, 32, 6];
        let (file, kind) = uploader
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: "private".into(),
                    filename: "withdrawal-fixture.bin".into(),
                    data: data.clone(),
                    conversation: Some(direct.clone()),
                    client_file_id: input.operation.to_string(),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await?;
        send_media_attachment(
            &author,
            &direct,
            file.clone(),
            kind,
            "撤回的附件说明".into(),
            884,
        )
        .await?;
        let attachment = forward_history(&recipient, &direct, 884)
            .await?
            .key
            .context("missing attachment key")?;
        recipient
            .messages_send(forward_intent(
                &direct,
                &destination,
                &attachment,
                885,
                false,
                false,
            )?)
            .await?;
        let copied = forward_history(&independent, &destination, 885)
            .await?
            .key
            .context("missing copy key")?;
        let bytes = data.len() as i64;
        let mime = "application/octet-stream";
        ensure!(
            original_reader
                .download_attachment(&file, bytes, mime)
                .await?
                == data
        );
        author
            .messages_send(retraction_intent(&direct, attachment, 886))
            .await?;
        ensure!(
            copied_reader
                .download_attachment(&file, bytes, mime)
                .await?
                == data
        );
        // Bob remains a participant in the independently forwarded message until its own withdrawal.
        ensure!(
            original_reader
                .download_attachment(&file, bytes, mime)
                .await?
                == data
        );
        ensure!(uploader
            .download_attachment(&file, bytes, mime)
            .await
            .is_err());
        recipient
            .messages_send(retraction_intent(&destination, copied, 887))
            .await?;
        ensure!(
            original_reader
                .download_attachment(&file, bytes, mime)
                .await
                .is_err()
                && copied_reader
                    .download_attachment(&file, bytes, mime)
                    .await
                    .is_err()
        );
        send_history_text(&author, &direct, 888, "撤回之后的新消息").await?;
        let offline = forward_dm(a, c);
        send_history_text(&author, &offline, 889, "离线撤回原文").await?;
        let target = forward_history(&independent, &offline, 889)
            .await?
            .key
            .context("missing offline withdrawal key")?;
        verify_retraction_queue(input, &alice, &independent, &offline, target).await?;
        Ok(
            serde_json::json!({ "probe":"native-retraction", "non_author_denied":true,
            "incorrect_key_denied":true, "retry_idempotent":true, "duplicate_operation_denied":true,
            "native_online_retraction":true, "history_identity_preserved":true, "retained_pts_scrubbed":true,
            "search_forward_and_edit_denied":true, "attachment_access_follows_visible_references":true,
            "durable_retraction_replayed":true }),
        )
    }

    /// Verifies that an offline withdrawal replays once and retains its receipt after reopen.
    async fn verify_retraction_queue(
        input: &Input,
        sender: &Link,
        reader: &AccountSession,
        conversation: &ConversationRef,
        target: im_protocol::protocol::MessageKey,
    ) -> Result<()> {
        let id = Uuid::now_v7();
        let open = |runtime: &ProtocolClientRuntime| {
            let runtime = runtime.clone();
            async move {
                NativeImOutbox::attach(
                    &runtime,
                    tokio::runtime::Handle::current(),
                    input.storage_root.clone(),
                    &["native-retraction"],
                )
                .await
            }
        };
        let queue = open(&sender.runtime).await?;
        sender.runtime.disconnect().await?;
        queue
            .queue_retraction(conversation.clone(), id, target.clone())
            .await?;
        ensure!(matches!(
            queue.status(id).await?,
            Some(AppOutboxStatus::Queued)
        ));
        drop(queue);

        let reconnected = connect(input, &input.identities[0]).await?;
        ensure!(
            sender.scope == reconnected.scope,
            "queued withdrawal changed scope"
        );
        let reopened = open(&reconnected.runtime).await?;
        let receipt = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                match reopened.status(id).await? {
                    Some(AppOutboxStatus::Sent(value)) => return Ok::<_, anyhow::Error>(value),
                    Some(AppOutboxStatus::Rejected { code }) => {
                        return Err(anyhow!("queued withdrawal rejected ({code})"))
                    }
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .context("queued withdrawal did not replay")??;
        reopened
            .queue_retraction(conversation.clone(), id, target.clone())
            .await?;
        ensure!(
            matches!(reopened.status(id).await?, Some(AppOutboxStatus::Sent(value)) if value == receipt)
        );
        let row = forward_history(reader, conversation, target.random_id).await?;
        ensure!(row.key == Some(target));
        let applied_at = receipt
            .key
            .context("missing withdrawal receipt key")?
            .conv_seq;
        ensure!(im_protocol::wire2::retraction::withdrawal_position(&row) == Some(applied_at));
        reconnected.runtime.disconnect().await?;
        Ok(())
    }

    /// Verifies an offline add and live removal against the same private history row.
    async fn exercise_reactions(input: &Input) -> Result<serde_json::Value> {
        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let a = alice
            .scope
            .account_user_id()
            .context("missing reaction author")?;
        let b = bob
            .scope
            .account_user_id()
            .context("missing reaction reader")?;
        let author = AccountSession::with_transport(a, alice.transport.clone());
        let recipient = AccountSession::with_transport(b, bob.transport.clone());
        let conversation = forward_dm(a, b);
        let sequence = send_history_text(&author, &conversation, 6951, "回应验收原消息").await?;
        ensure!(sequence > 9_007_199_254_740_992);
        wait_for_retraction_text(&alice, b, sequence, "回应验收原消息").await?;
        wait_for_retraction_text(&bob, a, sequence, "回应验收原消息").await?;
        let target = forward_history(&recipient, &conversation, 6951)
            .await?
            .key
            .context("missing exact reaction key")?;
        let open_queue = |runtime: ProtocolClientRuntime| async move {
            NativeImOutbox::attach(
                &runtime,
                tokio::runtime::Handle::current(),
                input.storage_root.clone(),
                &["native-reactions"],
            )
            .await
        };
        let queue = open_queue(bob.runtime.clone()).await?;
        bob.runtime.disconnect().await?;
        let add = Uuid::now_v7();
        queue
            .queue_reaction(
                conversation.clone(),
                add,
                target.clone(),
                "👍".into(),
                false,
            )
            .await?;
        ensure!(matches!(
            queue.status(add).await?,
            Some(AppOutboxStatus::Queued)
        ));
        drop(queue);
        drop(recipient);
        let original_scope = bob.scope.clone();
        drop(bob);
        let bob = connect(input, &input.identities[1]).await?;
        ensure!(
            bob.scope == original_scope,
            "reaction moved to a different outbox scope"
        );
        let queue = open_queue(bob.runtime.clone()).await?;
        let receipt = wait_for_reaction_receipt(&queue, add).await?;
        let added = receipt
            .key
            .as_ref()
            .context("missing add receipt key")?
            .conv_seq;
        ensure!(added == sequence + 1);
        queue
            .queue_reaction(
                conversation.clone(),
                add,
                target.clone(),
                "👍".into(),
                false,
            )
            .await?;
        ensure!(
            matches!(queue.status(add).await?, Some(AppOutboxStatus::Sent(value)) if value == receipt)
        );
        for (link, peer, selected) in [(&alice, b, false), (&bob, a, true)] {
            let visible = cached_reaction(link, peer, sequence, added).await?;
            let [result] = visible.results.as_slice() else {
                return Err(anyhow!("expected a single live reaction"));
            };
            ensure!(result.count == 1 && result.chosen == selected && result.emoji == "👍");
        }
        let remove = Uuid::now_v7();
        queue
            .queue_reaction(conversation.clone(), remove, target, "👍".into(), true)
            .await?;
        let removed = wait_for_reaction_receipt(&queue, remove)
            .await?
            .key
            .context("missing remove receipt key")?
            .conv_seq;
        ensure!(removed == added + 1);
        for (link, peer) in [(&alice, b), (&bob, a)] {
            ensure!(cached_reaction(link, peer, sequence, removed)
                .await?
                .results
                .is_empty());
        }
        ensure!(
            send_history_text(&author, &conversation, 6952, "回应后的新消息").await? == removed + 1
        );
        bob.runtime.disconnect().await?;
        alice.runtime.disconnect().await?;
        Ok(
            serde_json::json!({ "probe": "native-message-reaction", "original_sequence": sequence.to_string(),
            "offline_queue_replayed": true, "identical_intent_reused_receipt": true,
            "both_native_caches_converged": true, "last_removal_preserved_position": true }),
        )
    }

    /// Reads the account's live scoped cache to prove a push or catchup applied the version.
    async fn cached_reaction(
        link: &Link,
        peer: i64,
        sequence: i64,
        revision: i64,
    ) -> Result<im_protocol::protocol::MessageReactionRevision> {
        use im_protocol::protocol::StoredMessage;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let rows = link
                    .storage
                    .read_envelope_history_records(&link.scope, peer, sequence..=sequence, 1, true)
                    .await?;
                if let Some(row) = rows.first() {
                    let message = StoredMessage::decode(row.as_slice())?;
                    if let Some(value) = message
                        .annotations
                        .and_then(|value| value.reaction_revision)
                        .filter(|value| value.as_of_conv_seq == revision)
                    {
                        return Ok::<_, anyhow::Error>(value);
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .with_context(|| format!("account cache did not receive reaction position {revision}"))?
    }

    /// Polls the durable queue without interpreting a transport error as a terminal outcome.
    async fn wait_for_reaction_receipt(
        queue: &NativeImOutbox,
        id: Uuid,
    ) -> Result<im_protocol::protocol::SendResult> {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                match queue.status(id).await? {
                    Some(AppOutboxStatus::Sent(value)) => return Ok(value),
                    Some(AppOutboxStatus::Rejected { code }) => {
                        return Err(anyhow!("queued reaction rejected ({code})"))
                    }
                    _ => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .context("queued reaction did not receive a receipt")?
    }

    /// Verifies exact-source idempotency, provenance and independent authorization of the forwarded attachment.
    async fn exercise_forward(input: &Input) -> Result<serde_json::Value> {
        use im_protocol::protocol::MessageKey;
        let alice = connect(input, &input.identities[0]).await?;
        let bob = connect(input, &input.identities[1]).await?;
        let carol = connect(input, &input.identities[2]).await?;
        let a = alice
            .scope
            .account_user_id()
            .context("missing source sender")?;
        let b = bob.scope.account_user_id().context("missing forwarder")?;
        let c = carol
            .scope
            .account_user_id()
            .context("missing destination reader")?;
        let sender = AccountSession::with_transport(a, alice.transport.clone());
        let forwarder = AccountSession::with_transport(b, bob.transport.clone());
        let receiver = AccountSession::with_transport(c, carol.transport.clone());
        let source = forward_dm(a, b);
        let destination = forward_dm(b, c);
        let seq = send_history_text(&sender, &source, 821, "中文转发原文").await?;
        ensure!(
            seq > 9_007_199_254_740_992,
            "fixture needs a full-width source sequence"
        );
        let key = MessageKey {
            conv_seq: seq,
            author_user_id: a,
            random_id: 821,
        };
        let intent = forward_intent(&source, &destination, &key, 831, false, false)?;
        let first = forwarder
            .messages_send(intent.clone())
            .await
            .map_err(stage("commit text forward"))?;
        let replay = forwarder
            .messages_send(intent)
            .await
            .map_err(stage("replay text forward"))?;
        ensure!(
            first.results.len() == 1
                && replay.results.len() == 1
                && !first.results[0].duplicate
                && replay.results[0].duplicate
                && first.results[0].key == replay.results[0].key
                && first.results[0].pts == replay.results[0].pts,
            "forward replay allocated another position"
        );
        let received = forward_history(&receiver, &destination, 831).await?;
        let origin = received
            .annotations
            .as_ref()
            .and_then(|v| v.forward_origin.as_ref())
            .context("missing attested forward annotation")?;
        ensure!(
            origin.attested
                && origin.conversation.as_ref() == Some(&source)
                && origin.source.as_ref() == Some(&key)
                && origin.author_user_id == a
                && !origin.author_name.is_empty(),
            "wrong source provenance"
        );
        let Some(message_envelope::Payload::Plain(content)) =
            received.envelope.as_ref().and_then(|v| v.payload.as_ref())
        else {
            return Err(anyhow!("missing forwarded body"));
        };
        ensure!(
            content.origin.is_none()
                && matches!(content.kind.as_ref(), Some(message_content::Kind::Text(text)) if text.text == "中文转发原文"),
            "forward body could not be consumed by compatible readers"
        );
        let position = account_positions(&receiver).await?;
        ensure!(
            matches!(
                receiver
                    .messages_send(forward_intent(
                        &source,
                        &destination,
                        &key,
                        832,
                        false,
                        false
                    )?)
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "unrelated account could forward a private source"
        );
        ensure!(
            account_positions(&receiver).await? == position,
            "denied forward advanced destination positions"
        );

        let protected = sender
            .messages_send(MessagesSendRequest {
                envelopes: vec![MessageEnvelope {
                    version: 1,
                    conversation: Some(source.clone()),
                    random_id: 822,
                    payload: Some(message_envelope::Payload::Plain(MessageContent {
                        noforwards: true,
                        kind: Some(message_content::Kind::Text(TextContent {
                            text: "受保护原文".into(),
                            ..Default::default()
                        })),
                        ..Default::default()
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .await?;
        let protected = protected
            .results
            .first()
            .and_then(|receipt| receipt.key.as_ref())
            .context("missing protected message key")?;
        let before_denials = account_positions(&forwarder).await?;
        ensure!(
            matches!(
                forwarder
                    .messages_send(forward_intent(
                        &source,
                        &destination,
                        protected,
                        833,
                        false,
                        false
                    )?)
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 403, .. },
                    ..
                })
            ),
            "protected content was forwarded"
        );
        ensure!(
            matches!(
                forwarder
                    .messages_send(forward_intent(
                        &source,
                        &destination,
                        &key,
                        831,
                        true,
                        false
                    )?)
                    .await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 409, .. },
                    ..
                })
            ),
            "changed forward intent reused the receipt"
        );
        ensure!(
            account_positions(&forwarder).await? == before_denials,
            "rejected forwards changed the sender's positions"
        );

        let sender_files = connect_attachment_file(input, &input.identities[0], &alice).await?;
        let receiver_files = connect_attachment_file(input, &input.identities[2], &carol).await?;
        let uploader = FileProtocolClient::from_file_runtime(&sender_files);
        let downloader = FileProtocolClient::from_file_runtime(&receiver_files);
        let bytes = vec![0_u8, 159, 7, 174, 240, 5, 88];
        let (file_id, kind) = uploader
            .upload_message_attachment(
                FileUploadRequest {
                    bucket: "private".into(),
                    filename: "forward-fixture.bin".into(),
                    data: bytes.clone(),
                    conversation: Some(source.clone()),
                    client_file_id: input.operation.to_string(),
                    ..Default::default()
                },
                || false,
                |_| {},
            )
            .await
            .map_err(stage("upload forward fixture"))?;
        ensure!(
            kind == MediaType::File,
            "forward fixture must use a normal file"
        );
        send_media_attachment(
            &sender,
            &source,
            file_id.clone(),
            kind,
            "应移除的附件说明".into(),
            823,
        )
        .await?;
        ensure!(
            downloader
                .download_attachment(&file_id, bytes.len() as i64, "application/octet-stream")
                .await
                .is_err(),
            "file was visible before forwarding created a destination message"
        );
        let file_source = forward_history(&forwarder, &source, 823)
            .await?
            .key
            .context("missing attachment source key")?;
        forwarder
            .messages_send(forward_intent(
                &source,
                &destination,
                &file_source,
                834,
                true,
                true,
            )?)
            .await
            .map_err(stage("commit recipient attachment forward"))?;
        let copied = forward_history(&receiver, &destination, 834).await?;
        let received_sequence = copied
            .key
            .as_ref()
            .context("missing forwarded message key")?
            .conv_seq;
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                if carol
                    .updates
                    .get_local_messages_backward(1, b, i64::MAX, 20)
                    .await?
                    .iter()
                    .any(|message| message.message_id == received_sequence)
                {
                    return Ok::<(), RpcError>(());
                }
                tokio::time::sleep(Duration::from_millis(35)).await;
            }
        })
        .await
        .context("online SDK did not synchronize the forwarded attachment")??;
        let anonymous = copied
            .annotations
            .as_ref()
            .and_then(|value| value.forward_origin.as_ref())
            .context("missing anonymous origin")?;
        ensure!(
            anonymous.attested
                && anonymous.author_user_id == 0
                && anonymous.author_name.is_empty()
                && anonymous.conversation.is_none()
                && anonymous.source.is_none()
                && anonymous.date_ms == 0,
            "anonymous forward exposed source identity"
        );
        let Some(message_envelope::Payload::Plain(content)) = copied
            .envelope
            .as_ref()
            .and_then(|value| value.payload.as_ref())
        else {
            return Err(anyhow!("missing forwarded attachment body"));
        };
        ensure!(
            matches!(content.kind.as_ref(), Some(message_content::Kind::Media(media))
            if media.caption.is_empty() && media.file.as_ref().is_some_and(|file| file.file_id == file_id)),
            "forwarded attachment changed ID or kept caption"
        );
        let downloaded = downloader
            .download_attachment(&file_id, bytes.len() as i64, "application/octet-stream")
            .await
            .map_err(stage("download forwarded attachment"))?;
        ensure!(downloaded == bytes, "forwarded attachment content differed");
        for link in [alice, bob, carol] {
            link.runtime.disconnect().await?;
        }
        Ok(
            serde_json::json!({"probe":"native-forward", "text_replay_idempotent":true, "protected_denied":true,
            "unrelated_source_denied":true, "changed_retry_rejected":true, "attachment_acl_follows_destination":true,
            "attachment_sha256":hex::encode(Sha256::digest(&downloaded)), "anonymous_and_caption_removed":true,
            "online_sdk_attachment_sync":true}),
        )
    }

    /// Exercises real pushes, offline replay and history authorization through a removal and rejoin.
    async fn exercise_group_history(
        input: &Input,
        links: &mut [Link],
        store: &NativeGroupOperations,
        group: &ConversationRef,
    ) -> Result<serde_json::Value> {
        let owner = &links[0];
        let retained = &links[1];
        let member = &links[2];
        let sender = AccountSession::with_transport(
            owner.scope.account_user_id().context("missing owner")?,
            owner.transport.clone(),
        );
        let member_id = member.scope.account_user_id().context("missing member")?;
        let reader = AccountSession::with_transport(member_id, member.transport.clone());
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                let page = retained
                    .updates
                    .get_dialogs_page(0, 20, 0)
                    .await
                    .map_err(stage("local group dialog list"))?;
                if page.dialogs.iter().any(|dialog| {
                    dialog.peer_type == 2 && dialog.peer_id == group.id && dialog.top_message == 0
                }) {
                    return Ok::<(), anyhow::Error>(());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .context("empty invited group did not appear")??;
        let mut discovered = [false; 2];
        for (index, identity) in [input.cold_device.as_ref(), input.legacy_device.as_ref()]
            .into_iter()
            .enumerate()
        {
            let Some(identity) = identity else { continue };
            let fresh = connect_with_checkpoint(input, identity, index == 1).await?;
            ensure!(
                fresh.scope.account_ref == retained.scope.account_ref
                    && fresh.scope.device_ref != retained.scope.device_ref,
                "expected a new device of the existing invited account"
            );
            let page = fresh
                .updates
                .get_dialogs_page(0, 20, 0)
                .await
                .map_err(stage("fixture device dialog snapshot"))?;
            ensure!(
                page.dialogs.iter().any(|dialog| dialog.peer_type == 2
                    && dialog.peer_id == group.id
                    && dialog.top_message == 0),
                "the preexisting empty group was missing from fixture device {index}"
            );
            fresh
                .runtime
                .disconnect()
                .await
                .map_err(stage("close fixture device"))?;
            discovered[index] = true;
        }
        let first = send_history_text(&sender, group, 27101, "入群期间").await?;
        wait_for_group_positions(retained, group.id, &[first]).await?;
        let read = MessagesGetHistoryRequest {
            conversation: Some(group.clone()),
            limit: 3,
            ..Default::default()
        };
        let initial = history_positions(member, read.clone())
            .await
            .map_err(stage("initial group history"))?;
        ensure!(initial == [first], "initial authorized page differs");
        if input.verify_dialog_unread {
            ensure!(
                set_manual_unread(&reader, 2, group.id, true).await?,
                "member could not mark group"
            );
            wait_for_unread(member, 2, group.id, true).await?;
        }
        retained
            .runtime
            .disconnect()
            .await
            .map_err(stage("suspend retained reader"))?;

        let remove = Uuid::new_v4();
        store
            .queue_removal(remove, group.id, member_id)
            .await
            .map_err(stage("queue history removal"))?;
        ensure!(store
            .dispatch_next(owner.transport.as_ref())
            .await
            .map_err(stage("remove member"))?);
        ensure!(
            matches!(
                store
                    .removal_status(remove)
                    .await
                    .map_err(stage("removal receipt"))?,
                Some(GroupInvitationStatus::Completed { changed: true, .. })
            ),
            "removal did not change the roster"
        );
        let hidden = send_history_text(&sender, group, 27102, "离群间隙").await?;
        ensure!(
            matches!(
                history_positions(member, read.clone()).await,
                Err(RpcError {
                    diagnostic: SdkErrorKind::Api { code: 404, .. },
                    ..
                })
            ),
            "removed member retained history access"
        );
        if input.verify_group_replies {
            use im_protocol::protocol::{MessageKey, MessageRelation, RelationKind};
            let mut request = history_text_request(group, 27118, "离群后不可回复");
            request
                .envelopes
                .first_mut()
                .context("missing reply envelope")?
                .relation = Some(MessageRelation {
                kind: RelationKind::Reply as i32,
                target: Some(MessageKey {
                    conv_seq: first,
                    ..Default::default()
                }),
            });
            ensure!(
                matches!(
                    reader.messages_send(request).await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "removed member was able to reply"
            );
        }
        if input.verify_message_search {
            ensure!(
                matches!(
                    reader
                        .search_wire2_messages(group.clone(), "期间".into(), 0, 25)
                        .await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "removed member retained search access"
            );
        }
        if input.verify_dialog_unread {
            ensure!(
                matches!(
                    set_manual_unread(&reader, 2, group.id, false).await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "removed member could mark the group"
            );
        }
        let forward_dm = forward_dm(sender.user_id(), member_id);
        if input.verify_forward {
            let known = im_protocol::protocol::MessageKey {
                conv_seq: first,
                author_user_id: sender.user_id(),
                random_id: 27101,
            };
            let direct_seq =
                send_history_text(&sender, &forward_dm, 27104, "转发到群的原文").await?;
            let direct = im_protocol::protocol::MessageKey {
                conv_seq: direct_seq,
                author_user_id: sender.user_id(),
                random_id: 27104,
            };
            let baseline = account_positions(&reader).await?;
            ensure!(
                matches!(
                    reader
                        .messages_send(forward_intent(
                            group,
                            &forward_dm,
                            &known,
                            27105,
                            false,
                            false
                        )?)
                        .await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "removed member forwarded a group source"
            );
            ensure!(
                matches!(
                    reader
                        .messages_send(forward_intent(
                            &forward_dm,
                            group,
                            &direct,
                            27106,
                            false,
                            false
                        )?)
                        .await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "removed member forwarded into the group"
            );
            ensure!(
                account_positions(&reader).await? == baseline,
                "denied group forward changed the reader positions"
            );
        }

        let invite = Uuid::new_v4();
        store
            .queue_invitation(invite, group.id, member_id)
            .await
            .map_err(stage("queue history rejoin"))?;
        ensure!(store
            .dispatch_next(owner.transport.as_ref())
            .await
            .map_err(stage("reinvite member"))?);
        ensure!(
            matches!(
                store
                    .invitation_status(invite)
                    .await
                    .map_err(stage("invitation receipt"))?,
                Some(GroupInvitationStatus::Completed { changed: true, .. })
            ),
            "rejoin did not change the roster"
        );
        let latest = send_history_text(&sender, group, 27103, "重新入群后").await?;
        ensure!(
            first < hidden && hidden < latest,
            "group messages were not ordered"
        );
        let rejoined = history_positions(member, read.clone())
            .await
            .map_err(stage("rejoined group history"))?;
        let around = history_positions(
            member,
            MessagesGetHistoryRequest {
                around_conv_seq: hidden,
                limit: 2,
                ..read
            },
        )
        .await
        .map_err(stage("rejoined around page"))?;
        ensure!(
            rejoined == [latest, first] && around == rejoined,
            "rejoined member saw a hidden interval"
        );
        if input.verify_message_search {
            let matches = reader
                .search_wire2_messages(group.clone(), "入群".into(), 0, 25)
                .await?;
            let forbidden = reader
                .search_wire2_messages(group.clone(), "离群间隙".into(), 0, 25)
                .await?;
            ensure!(
                search_sequences(&matches)? == rejoined && forbidden.messages.is_empty(),
                "group search did not honor the visible membership intervals"
            );
        }
        if input.verify_dialog_unread {
            ensure!(
                set_manual_unread(&reader, 2, group.id, false).await?,
                "rejoined member could not clear the mark"
            );
            wait_for_unread(member, 2, group.id, false).await?;
        }
        if input.verify_forward {
            let invisible = im_protocol::protocol::MessageKey {
                conv_seq: hidden,
                author_user_id: sender.user_id(),
                random_id: 27102,
            };
            let visible = im_protocol::protocol::MessageKey {
                conv_seq: first,
                author_user_id: sender.user_id(),
                random_id: 27101,
            };
            ensure!(
                matches!(
                    reader
                        .messages_send(forward_intent(
                            group,
                            &forward_dm,
                            &invisible,
                            27107,
                            false,
                            false
                        )?)
                        .await,
                    Err(RpcError {
                        diagnostic: SdkErrorKind::Api { code: 404, .. },
                        ..
                    })
                ),
                "rejoined member forwarded an absence-interval message"
            );
            reader
                .messages_send(forward_intent(
                    group,
                    &forward_dm,
                    &visible,
                    27108,
                    false,
                    false,
                )?)
                .await?;
            let forwarded = forward_history(&sender, &forward_dm, 27108).await?;
            ensure!(
                forwarded
                    .annotations
                    .and_then(|value| value.forward_origin)
                    .is_some_and(|origin| origin.attested
                        && origin.conversation.as_ref() == Some(group)
                        && origin.source.as_ref() == Some(&visible)),
                "visible group forward lost its source identity"
            );
        }

        if input.verify_text_edit {
            use im_protocol::protocol::MessageKey;
            let absent = MessageKey {
                conv_seq: hidden,
                author_user_id: sender.user_id(),
                random_id: 27102,
            };
            let visible = MessageKey {
                conv_seq: first,
                author_user_id: sender.user_id(),
                random_id: 27101,
            };
            let baseline = account_positions(&reader).await?;
            sender
                .messages_send(text_edit_intent(group, absent, 27109, "离群期间的消息修订"))
                .await?;
            ensure!(
                account_positions(&reader).await? == baseline,
                "edit leaked into the rejoined member's PTS"
            );
            sender
                .messages_send(text_edit_intent(group, visible, 27110, "可见群消息修订"))
                .await?;
            ensure!(
                account_positions(&reader).await?.0 == baseline.0 + 1,
                "visible group edit did not reach the member"
            );
            let matches = reader
                .search_wire2_messages(group.clone(), "可见群消息修订".into(), 0, 25)
                .await?;
            ensure!(search_sequences(&matches)? == [first]);
        }
        if input.verify_retraction {
            use im_protocol::{protocol::MessageKey, wire2::retraction::withdrawal_position};
            let hidden_key = MessageKey {
                conv_seq: hidden,
                author_user_id: sender.user_id(),
                random_id: 27102,
            };
            let visible_key = MessageKey {
                conv_seq: first,
                author_user_id: sender.user_id(),
                random_id: 27101,
            };
            let baseline = account_positions(&reader).await?;
            sender
                .messages_send(retraction_intent(group, hidden_key, 27111))
                .await?;
            ensure!(
                account_positions(&reader).await? == baseline,
                "rejoined member received a hidden withdrawal"
            );
            sender
                .messages_send(retraction_intent(group, visible_key, 27112))
                .await?;
            ensure!(account_positions(&reader).await?.0 == baseline.0 + 1);
            ensure!(withdrawal_position(&forward_history(&reader, group, 27101).await?).is_some());
        }

        links[1] = connect(input, &input.identities[1]).await?;
        let recovered = [latest, hidden, first];
        wait_for_group_positions(&links[1], group.id, &recovered).await?;
        let replies = if input.verify_group_replies {
            Some(
                verify_group_reply_queue(
                    input,
                    &links[2],
                    &links[1],
                    group,
                    &reader,
                    &sender,
                    [first, hidden, latest],
                )
                .await?,
            )
        } else {
            None
        };
        let decimal = |positions: &[i64]| positions.iter().map(i64::to_string).collect::<Vec<_>>();
        Ok(serde_json::json!({
            "empty_group_visible": true, "fresh_device_discovered_group": discovered[0],
            "legacy_device_discovered_group": discovered[1],
            "online_push": first.to_string(), "disconnected_replay": decimal(&recovered),
            "initial": decimal(&initial), "removed_status": 404, "hidden": hidden.to_string(),
            "rejoined": decimal(&rejoined), "around": decimal(&around),
            "search_membership_verified": input.verify_message_search,
            "manual_unread_membership_verified": input.verify_dialog_unread,
            "forward_membership_verified": input.verify_forward,
            "text_edit_membership_verified": input.verify_text_edit,
            "retraction_membership_verified": input.verify_retraction,
            "group_replies": replies,
        }))
    }

    /// Confirms that a group reply uses the existing durable queue and only targets the sender's visible history.
    async fn verify_group_reply_queue(
        input: &Input,
        author: &Link,
        observer: &Link,
        group: &ConversationRef,
        author_account: &AccountSession,
        source_account: &AccountSession,
        [first, hidden, latest]: [i64; 3],
    ) -> Result<serde_json::Value> {
        use im_protocol::protocol::{MessageKey, MessageRelation, RelationKind};

        let conversation = format!("chat:{}", group.id);
        let queue = NativeImOutbox::attach(
            &author.runtime,
            tokio::runtime::Handle::current(),
            input.storage_root.clone(),
            &["native-group-reply"],
        )
        .await?;
        let absent = Uuid::now_v7();
        let baseline = account_positions(author_account).await?;
        queue
            .queue_text_reply(
                &conversation,
                absent,
                &hidden.to_string(),
                "不应回复离群期间的消息".into(),
            )
            .await?;
        ensure!(
            matches!(
                wait_for_outbox_result(&queue, absent)
                    .await
                    .context("hidden group reply did not settle")?,
                AppOutboxStatus::Rejected { code: 404 }
            ),
            "rejoined member replied to a hidden source"
        );
        ensure!(
            account_positions(author_account).await? == baseline,
            "denied reply advanced account positions"
        );

        let id = Uuid::now_v7();
        let target = first.to_string();
        let body = "回复原有授权区间里的消息";
        queue
            .queue_text_reply(&conversation, id, &target, body.into())
            .await?;
        let AppOutboxStatus::Sent(receipt) = wait_for_outbox_result(&queue, id)
            .await
            .context("visible group reply did not settle")?
        else {
            return Err(anyhow!("visible group reply rejected"));
        };
        let key = receipt
            .key
            .as_ref()
            .context("missing canonical group reply key")?;
        ensure!(key.conv_seq == latest + 1 && key.author_user_id == author_account.user_id());
        queue
            .queue_text_reply(&conversation, id, &target, body.into())
            .await?;
        ensure!(
            matches!(queue.status(id).await?, Some(AppOutboxStatus::Sent(value)) if value == receipt)
        );
        ensure!(
            matches!(
                queue
                    .queue_text_reply(&conversation, id, &latest.to_string(), body.into())
                    .await,
                Err(SdkError {
                    diagnostic: SdkErrorKind::Api { code: 409, .. },
                    ..
                })
            ),
            "same operation accepted a different reply target"
        );

        let original = MessageKey {
            conv_seq: first,
            author_user_id: source_account.user_id(),
            random_id: 27101,
        };
        let reply = forward_history(source_account, group, key.random_id).await?;
        let envelope = reply.envelope.context("missing stored reply envelope")?;
        ensure!(
            reply.key.as_ref() == Some(key)
                && envelope.relation
                    == Some(MessageRelation {
                        kind: RelationKind::Reply as i32,
                        target: Some(original),
                    }),
            "history did not return the author and random ID resolved by the gateway"
        );
        ensure!(
            matches!(envelope.payload.as_ref(), Some(message_envelope::Payload::Plain(content))
            if matches!(content.kind.as_ref(), Some(message_content::Kind::Text(text)) if text.text == body))
        );
        wait_for_group_positions(observer, group.id, &[key.conv_seq, latest, hidden, first])
            .await?;
        Ok(
            serde_json::json!({ "reply_position": key.conv_seq.to_string(), "source_position": target,
            "removed_rejected": true, "gap_rejected": true, "idempotent": true, "changed_target_rejected": true,
            "live_projection_seen": true, "canonical_history_key_verified": true }),
        )
    }

    /// Waits for the durable queue to report a terminal message outcome.
    async fn wait_for_outbox_result(queue: &NativeImOutbox, id: Uuid) -> Result<AppOutboxStatus> {
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let Some(
                    status @ (AppOutboxStatus::Sent(_) | AppOutboxStatus::Rejected { .. }),
                ) = queue.status(id).await?
                {
                    return Ok(status);
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .context("durable message did not settle")?
    }

    /// Reads bounded secrets from stdin, runs with a deadline and emits no private input.
    #[tokio::main(flavor = "current_thread")]
    pub(super) async fn run() -> ExitCode {
        let _ = mp_sdk_core::tracing_subscriber::fmt()
            .with_writer(io::stderr)
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .try_init();
        let result: Result<_> = async {
            let mut bytes = Zeroizing::new(vec![]);
            io::stdin()
                .lock()
                .take(16 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 16 * 1024, "fixture input exceeds limit");
            let input: Input =
                serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid fixture JSON"))?;
            tokio::time::timeout(Duration::from_secs(60), exercise(input))
                .await
                .context("native group probe timed out")?
        }
        .await;
        match result {
            Ok(receipt) => {
                println!("{receipt}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("native group probe failed: {error:#}");
                ExitCode::FAILURE
            }
        }
    }
}
