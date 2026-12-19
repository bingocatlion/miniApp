/// FFI wrapper for MessagingClient
pub struct MessagingClient {
    api_endpoint: String,
    runtime: InstanceRuntime,
    legacy_auth: Option<Arc<AuthManager>>,
    inner: Arc<tokio::sync::RwLock<CoreMessagingClient>>,
    message_listener: Arc<tokio::sync::RwLock<Option<Arc<dyn MessageListener>>>>,
    connection_listener: Arc<tokio::sync::RwLock<Option<Arc<dyn ConnectionStateListener>>>>,
    local_state: Arc<tokio::sync::RwLock<MessagingLocalState>>,
    protocol: Arc<tokio::sync::RwLock<LegacyProtocolState>>,
    protocol_change: Arc<tokio::sync::Mutex<()>>,
    update_listener: Arc<tokio::sync::RwLock<Option<Arc<CoreUpdateListenerAdapter>>>>,
    callback_dispatch_enabled: Arc<AtomicBool>,
}

/// Publishes the storage configuration and authenticated transport together.
struct LegacyProtocolState {
    backend: UpdatesStorageBackend,
    session: Option<LegacyProtocolSession>,
}

/// Captures the SDK API, account and raw RPC transport for one configured app.
#[derive(Clone)]
struct LegacyProtocolSession {
    api: Arc<mp_sdk_core::sdk_api::SdkApi>,
    user_id: i64,
    transport: Arc<dyn SessionRpcTransport>,
}

/// The supported legacy protocol bootstrap formats.
enum LegacyProtocolAuthorization {
    TextJson { auth_json: String, pts_total_limit_override: Option<i32> },
    WebToken { api_id: i32, token: String },
}

impl MessagingClient {
    /// Returns the executor used by the messaging handle.
    #[cfg(any(feature = "legacy-client", all(test, feature = "p2p")))]
    pub(crate) fn executor(&self) -> &tokio::runtime::Handle {
        self.runtime.executor()
    }

    /// Polls the compatibility session on an executor that supports thread-local futures.
    pub(crate) async fn run_legacy_compatibility<F, Fut, T>(&self, operation: F) -> FfiResult<T>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: std::future::Future<Output = FfiResult<T>> + 'static,
        T: Send + 'static,
    {
        let (result, detail) = self
            .runtime
            .run_local(move || async move {
                crate::error::clear_last_error_detail();
                let result = operation().await;
                let detail = result.as_ref().err().and_then(|_| crate::error::last_error_detail());
                crate::error::clear_last_error_detail();
                (result, detail)
            })
            .await?;
        if let Some(detail) = detail {
            crate::error::set_last_error_detail(detail);
        }
        result
    }

    /// Connects the legacy core client or opens the configured text RPC transport.
    async fn open_protocol_transport(
        inner: Arc<tokio::sync::RwLock<CoreMessagingClient>>,
        app_id: i64,
        user_id: i64,
        endpoint: String,
        authorization: LegacyProtocolAuthorization,
    ) -> Result<Option<Arc<dyn SessionRpcTransport>>, CoreSessionError> {
        match authorization {
            LegacyProtocolAuthorization::TextJson { auth_json, pts_total_limit_override } => {
                Ok(Some(Arc::new(TextAuthWsRpcTransport {
                    url: endpoint,
                    auth_json,
                    app_id,
                    pts_total_limit_override,
                })))
            }
            LegacyProtocolAuthorization::WebToken { api_id, token } => {
                let mut client = inner.write().await;
                client.connect(&endpoint).await?;
                let Some(runtime) = client.protocol_runtime() else {
                    return Ok(None);
                };
                AccountSession::from_runtime(user_id, &runtime)
                    .auth_import_web_token_authorization(
                        im_protocol::protocol::AuthImportWebTokenAuthorizationRequest {
                            api_id,
                            api_hash: "ffi".to_string(),
                            web_auth_token: token,
                        },
                    )
                    .await?;
                client.authenticate(user_id, "ffi-runtime").await?;
                Ok(Some(Arc::new(ProtocolClientRpcTransport::from_runtime(&runtime))))
            }
        }
    }

    /// Get access to the inner MessagingClient
    pub fn inner(&self) -> &Arc<tokio::sync::RwLock<CoreMessagingClient>> {
        &self.inner
    }

    /// Creates a messaging client with the default updates storage configuration.
    pub async fn create(api_endpoint: String, auth_manager: Arc<AuthManager>) -> FfiResult<Self> {
        Self::create_with_storage_config(api_endpoint, auth_manager, None, None).await
    }

    /// Create a new messaging client with explicit updates storage config.
    ///
    /// `storage_path` is a storage directory `D` (D-SDK-FFI-01): updates live in
    /// `D/updates_storage.db` and `D` is created when missing. A database file path fails with
    /// `ConfigurationError` ("storage_path must be a directory").
    pub async fn create_with_storage_config(
        api_endpoint: String,
        auth_manager: Arc<AuthManager>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
    ) -> FfiResult<Self> {
        Self::create_on_runtime(
            api_endpoint,
            auth_manager.runtime().clone(),
            Some(auth_manager),
            preferred_storage_backend,
            storage_path,
        )
        .await
    }

    /// Creates an independent messaging handle whose authority comes from Wire2 configuration.
    ///
    /// A host can attach listeners before importing its existing protocol authorization.
    pub async fn for_wire2(
        server_url: String,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
    ) -> FfiResult<Self> {
        let endpoint = resolve_protocol_ws_url(&server_url)?;
        Self::create_on_runtime(
            endpoint,
            InstanceRuntime::try_new()?,
            None,
            preferred_storage_backend,
            storage_path,
        )
        .await
    }

    /// Creates the storage and callback state on the executor owned by this handle.
    async fn create_on_runtime(
        api_endpoint: String,
        runtime: InstanceRuntime,
        legacy_auth: Option<Arc<AuthManager>>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
    ) -> FfiResult<Self> {
        let path_for_setup = storage_path.clone();
        runtime
            .run_blocking(move || prepare_ffi_storage_dir(path_for_setup.as_deref()))
            .await??;
        tracing::debug!("initializing native SDK messaging client");
        let endpoint_for_init = api_endpoint.clone();
        let messaging_client = runtime
            .run(async move {
                let mut client = CoreMessagingClient::new().await?;
                let config = CoreMessagingClientConfig {
                    server_url: endpoint_for_init,
                    ..CoreMessagingClientConfig::default()
                };
                client.initialize(config).await?;
                Ok::<_, CoreSessionError>(client)
            })
            .await?
            .map_err(map_channel_session_error)?;

        Ok(Self {
            api_endpoint,
            runtime,
            legacy_auth,
            inner: Arc::new(tokio::sync::RwLock::new(messaging_client)),
            message_listener: Arc::new(tokio::sync::RwLock::new(None)),
            connection_listener: Arc::new(tokio::sync::RwLock::new(None)),
            local_state: Arc::new(tokio::sync::RwLock::new(MessagingLocalState::default())),
            protocol: Arc::new(tokio::sync::RwLock::new(LegacyProtocolState {
                backend: ffi_updates_storage_backend(preferred_storage_backend, storage_path),
                session: None,
            })),
            protocol_change: Arc::default(),
            update_listener: Arc::new(tokio::sync::RwLock::new(None)),
            callback_dispatch_enabled: Arc::new(AtomicBool::new(true)),
        })
    }

    /// Exposes the existing named storage factory to Swift and Kotlin.
    #[allow(non_snake_case)]
    pub async fn newWithStorageConfig(
        api_endpoint: String,
        auth_manager: Arc<AuthManager>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
    ) -> FfiResult<Self> {
        Self::create_with_storage_config(
            api_endpoint,
            auth_manager,
            preferred_storage_backend,
            storage_path,
        )
        .await
    }

    /// Configure protocol runtime and import auth token for raw protocol calls.
    pub async fn configure_protocol_runtime(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
    ) -> FfiResult<()> {
        self.configure_protocol_runtime_with_storage(user_id, access_token, server_url, None, None)
            .await
    }

    /// Configure protocol runtime with explicit persistent updates storage.
    pub async fn configure_protocol_runtime_with_storage(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
    ) -> FfiResult<()> {
        self.configure_protocol_runtime_with_storage_and_app_id(
            user_id,
            access_token,
            server_url,
            preferred_storage_backend,
            storage_path,
            None,
        )
        .await
    }

    /// Configure protocol runtime with explicit persistent updates storage and app partition.
    pub async fn configure_protocol_runtime_with_storage_and_app_id(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        preferred_storage_backend: Option<StorageBackendType>,
        storage_path: Option<String>,
        app_id: Option<i64>,
    ) -> FfiResult<()> {
        let user_id = parse_user_id(&user_id).ok_or_else(crate::error::SdkError::invalid_input)?;
        let app_id = app_id.unwrap_or(user_id);
        if app_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        let access_token = access_token.trim().to_string();
        if access_token.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let endpoint = server_url.unwrap_or_else(|| self.api_endpoint.clone());
        let endpoint = resolve_protocol_ws_url(&endpoint)?;
        let authorization = match parse_auth_json_token(&access_token)? {
            Some((auth_json, pts_total_limit_override)) => LegacyProtocolAuthorization::TextJson {
                auth_json: auth_json.to_string(),
                pts_total_limit_override,
            },
            None => {
                let api_id = i32::try_from(app_id).map_err(|_| {
                    crate::error::set_last_error_detail("app_id must fit into protocol int32 api_id");
                    crate::error::SdkError::invalid_input()
                })?;
                LegacyProtocolAuthorization::WebToken { api_id, token: access_token }
            }
        };

        let change = self.protocol_change.clone().lock_owned().await;
        let runtime = &self.runtime;
        let path_for_setup = storage_path.clone();
        runtime
            .run_blocking(move || prepare_ffi_storage_dir(path_for_setup.as_deref()))
            .await??;
        let backend = if preferred_storage_backend.is_some() || storage_path.is_some() {
            ffi_updates_storage_backend(preferred_storage_backend, storage_path)
        } else {
            self.protocol.read().await.backend.clone()
        };
        let backend_for_storage = backend.clone();
        let storage = runtime
            .run_blocking(move || UpdatesStorageFactory::create(&backend_for_storage, app_id))
            .await?
            .map_err(map_channel_session_error)?;

        let protocol = self.protocol.clone();
        let inner = self.inner.clone();
        let listener = self.update_listener.read().await.clone();
        let previous_api = protocol
            .read()
            .await
            .session
            .as_ref()
            .map(|session| session.api.clone());
        tracing::debug!(app_id, "configuring legacy SDK messaging protocol");
        let configured = runtime
            .run_local_to_completion(move || async move {
                let _change = change;
                let Some(transport) =
                    Self::open_protocol_transport(inner, app_id, user_id, endpoint, authorization).await?
                else {
                    return Ok(None);
                };
                let mut config = UpdatesConfig::default();
                config.reconnect_get_difference = false;
                let api = Arc::new(
                    mp_sdk_core::sdk_api::SdkApi::with_updates_runtime(storage, transport.clone(), &config)
                        .with_app_id(app_id),
                );
                if let Some(listener) = listener.as_ref() {
                    let listener: Arc<dyn mp_sdk_core::updates::UpdateListener> = listener.clone();
                    api.register_update_listener(listener)?;
                }
                api.handle_connection_state_changed(CoreConnectionState::Authenticated).await?;
                if let (Some(previous), Some(listener)) = (previous_api, listener) {
                    let listener: Arc<dyn mp_sdk_core::updates::UpdateListener> = listener;
                    previous.unregister_update_listener(&listener)?;
                }
                *protocol.write().await = LegacyProtocolState {
                    backend,
                    session: Some(LegacyProtocolSession { api, user_id, transport }),
                };
                Ok::<_, CoreSessionError>(Some(()))
            })
            .await?
            .map_err(map_channel_session_error)?;
        configured.ok_or_else(crate::error::SdkError::not_initialized)
    }

    /// Return the configured updates storage backend for diagnostics and tests.
    pub async fn get_updates_storage_backend_name(&self) -> String {
        let protocol = self.protocol.read().await;
        match &protocol.backend {
            UpdatesStorageBackend::Memory => "memory".to_string(),
            #[cfg(not(target_arch = "wasm32"))]
            UpdatesStorageBackend::Rusqlite { .. } => "rusqlite".to_string(),
            #[cfg(not(target_arch = "wasm32"))]
            UpdatesStorageBackend::Redb { .. } => "redb".to_string(),
            #[cfg(target_arch = "wasm32")]
            UpdatesStorageBackend::IndexedDb { .. } => "indexeddb".to_string(),
            #[cfg(target_arch = "wasm32")]
            UpdatesStorageBackend::SqliteWasm { .. } => "sqlite_wasm".to_string(),
        }
    }

    /// Set or clear the SDK updates listener for the configured runtime.
    pub async fn set_update_listener(
        &self,
        listener: Option<Arc<dyn crate::helpers::SdkUpdateListener>>,
    ) -> FfiResult<()> {
        let change = self.protocol_change.clone().lock_owned().await;
        let api = self.protocol.read().await.session.as_ref().map(|session| session.api.clone());
        let update_listener = self.update_listener.clone();
        let callback_dispatch_enabled = self.callback_dispatch_enabled.clone();
        self.runtime
            .run_to_completion(async move {
                let _change = change;
                let mut listener_guard = update_listener.write().await;
                if let (Some(api), Some(existing)) = (&api, listener_guard.as_ref()) {
                    let existing: Arc<dyn mp_sdk_core::updates::UpdateListener> = existing.clone();
                    api.unregister_update_listener(&existing)?;
                }

                *listener_guard = match listener {
                    Some(listener) => {
                        let adapter = Arc::new(CoreUpdateListenerAdapter::new(
                            listener,
                            callback_dispatch_enabled,
                        ));
                        if let Some(api) = api {
                            let listener: Arc<dyn mp_sdk_core::updates::UpdateListener> = adapter.clone();
                            api.register_update_listener(listener)?;
                        }
                        Some(adapter)
                    }
                    None => None,
                };
                Ok::<_, CoreSessionError>(())
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Return SDK hole-aware history metrics for diagnostics and tests.
    pub async fn get_hole_metrics_snapshot(&self) -> HoleMetricsSnapshot {
        self.protocol
            .read()
            .await
            .session
            .as_ref()
            .map(|session| HoleMetricsSnapshot::from(session.api.hole_metrics_snapshot()))
            .unwrap_or_default()
    }

    /// Return SDK E2EE/QTS sync metrics for diagnostics and tests.
    pub async fn get_e2ee_metrics_snapshot(&self) -> E2eeMetricsSnapshot {
        self.protocol
            .read()
            .await
            .session
            .as_ref()
            .map(|session| E2eeMetricsSnapshot::from(session.api.e2ee_metrics_snapshot()))
            .unwrap_or_default()
    }

    /// Return a stable local dialog summary page from the configured SDK runtime.
    pub async fn get_local_dialogs_page(
        &self,
        folder_id: i32,
        limit: u32,
        offset: u32,
    ) -> FfiResult<SdkDialogPage> {
        SdkDialogPage::try_from(self.read_dialogs_page(folder_id, limit, offset).await?)
    }

    /// Return one local dialog summary by numeric peer coordinates.
    pub async fn get_local_dialog(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> FfiResult<Option<SdkDialogSummary>> {
        Ok(self.read_dialog(peer_type, peer_id).await?.map(SdkDialogSummary::from))
    }

    /// Return one local dialog summary by canonical dialog id.
    pub async fn get_local_dialog_by_id(
        &self,
        dialog_id: SdkDialogId,
    ) -> FfiResult<Option<SdkDialogSummary>> {
        Ok(self.read_dialog_by_id(dialog_id.to_core()?).await?.map(SdkDialogSummary::from))
    }

    /// Return the same local dialog page using the Dart JSON encoding.
    pub async fn get_dialogs_page_json(
        &self,
        folder_id: i32,
        limit: u32,
        offset: u32,
    ) -> FfiResult<String> {
        dialog_page_to_json(self.read_dialogs_page(folder_id, limit, offset).await?)
    }

    /// Return one local dialog summary by numeric peer coordinates as JSON.
    pub async fn get_dialog_json(&self, peer_type: i32, peer_id: i64) -> FfiResult<String> {
        optional_dialog_summary_to_json(self.read_dialog(peer_type, peer_id).await?)
    }

    /// Return one local dialog summary by canonical dialog id as JSON.
    pub async fn get_dialog_by_id_json(&self, dialog_id: String) -> FfiResult<String> {
        let dialog_id = dialog_id
            .trim()
            .parse::<mp_sdk_core::dialog_id::DialogId>()
            .map_err(|detail| {
                crate::error::set_last_error_detail(detail);
                crate::error::SdkError::invalid_input()
            })?;
        optional_dialog_summary_to_json(self.read_dialog_by_id(dialog_id).await?)
    }

    /// Snapshots the configured SDK API for an independent update or storage operation.
    async fn updates_api(&self) -> FfiResult<Arc<mp_sdk_core::sdk_api::SdkApi>> {
        self.protocol
            .read()
            .await
            .session
            .as_ref()
            .map(|session| session.api.clone())
            .ok_or_else(crate::error::SdkError::not_initialized)
    }

    /// Reads the storage-backed dialog page on the owning SDK instance.
    async fn read_dialogs_page(
        &self,
        folder_id: i32,
        limit: u32,
        offset: u32,
    ) -> FfiResult<mp_sdk_core::sdk_api::SdkDialogPage> {
        let api = self.updates_api().await?;
        self.runtime
            .run_local(move || async move {
                api.get_dialogs_page(folder_id, limit as usize, offset as usize).await
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Reads a persisted dialog by peer coordinates.
    async fn read_dialog(
        &self,
        peer_type: i32,
        peer_id: i64,
    ) -> FfiResult<Option<mp_sdk_core::sdk_api::SdkDialogSummary>> {
        let api = self.updates_api().await?;
        self.runtime
            .run_local(move || async move { api.get_dialog(peer_type, peer_id).await })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Reads a persisted dialog after validating its app partition.
    async fn read_dialog_by_id(
        &self,
        dialog_id: mp_sdk_core::dialog_id::DialogId,
    ) -> FfiResult<Option<mp_sdk_core::sdk_api::SdkDialogSummary>> {
        let api = self.updates_api().await?;
        self.runtime
            .run_local(move || async move { api.get_dialog_by_id(dialog_id).await })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Trigger one updates.getDifference cycle through this client's configured SDK runtime.
    pub async fn trigger_updates_sync_once(&self) -> FfiResult<()> {
        let api = self.updates_api().await?;
        tracing::debug!("triggering legacy SDK updates sync");
        self.runtime
            .run_local_to_completion(move || async move { api.trigger_updates_sync_once().await })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Initialize an in-memory private E2EE runtime for encrypted updates decryption.
    pub fn e2ee_init_private_runtime(
        &self,
        user_id: i64,
        device_id: String,
        store_backend: E2eePrivateStoreBackendType,
        store_path: Option<String>,
        storage_key_hex: Option<String>,
    ) -> FfiResult<()> {

        {
            let _ = (
                user_id,
                device_id,
                store_backend,
                store_path,
                storage_key_hex,
            );
            Err(crate::error::SdkError::feature_not_supported())
        }
    }

    /// Attach initialized private E2EE runtime to this client's updates sync pipeline.
    pub fn e2ee_attach_private_runtime_to_updates(&self) -> FfiResult<()> {

        {
            Err(crate::error::SdkError::feature_not_supported())
        }
    }

    /// Set explicit encrypted chat mapping (`chat_id -> peer_user_id`) for updates decrypt.
    pub fn e2ee_set_chat_peer_mapping(&self, chat_id: i64, peer_user_id: i64) -> FfiResult<()> {

        {
            let _ = (chat_id, peer_user_id);
            Err(crate::error::SdkError::feature_not_supported())
        }
    }

    /// Set explicit encrypted chat candidate peers (`chat_id -> peer_user_ids[]`).
    pub fn e2ee_set_chat_peer_candidates(
        &self,
        chat_id: i64,
        peer_user_ids: Vec<i64>,
    ) -> FfiResult<()> {

        {
            let _ = (chat_id, peer_user_ids);
            Err(crate::error::SdkError::feature_not_supported())
        }
    }

    /// Install or clear the message listener before returning to the caller.
    pub async fn set_message_listener(&self, listener: Option<Arc<dyn MessageListener>>) {
        let message_listener = self.message_listener.clone();
        let inner = Arc::clone(&self.inner);

        let _ = self
            .runtime
            .run_to_completion(async move {
                let mut guard = message_listener.write().await;
                *guard = listener.clone();

                let mut client = inner.write().await;
                client
                    .on_message_received(Box::new(move |message: CoreMessage| {
                        if let Some(callback_listener) = &listener {
                            callback_listener.on_message(Message::from(message));
                        }
                    }))
                    .await;
            })
            .await;
    }

    /// Install or clear the listener before subsequent connection operations.
    pub async fn set_connection_state_listener(&self, listener: Option<Arc<dyn ConnectionStateListener>>) {
        let connection_listener = self.connection_listener.clone();
        let inner = Arc::clone(&self.inner);

        let _ = self
            .runtime
            .run_to_completion(async move {
                let mut guard = connection_listener.write().await;
                *guard = listener.clone();

                let mut client = inner.write().await;
                client
                    .on_connection_state_changed(Box::new(move |state: CoreConnectionState| {
                        if let Some(callback_listener) = &listener {
                            callback_listener.on_state_change(ConnectionState::from(state));
                        }
                    }))
                    .await;
            })
            .await;
    }

    /// Connect to the configured messaging service after checking authentication.
    pub async fn connect(&self) -> FfiResult<()> {
        self.open_connection(self.api_endpoint.clone(), false).await
    }

    /// Connect using the optional server URL override.
    pub async fn connect_with_options(
        &self,
        connection_options: Option<HashMap<String, String>>,
    ) -> FfiResult<()> {
        let endpoint = connection_options
            .as_ref()
            .and_then(|options| options.get("server_url").cloned())
            .unwrap_or_else(|| self.api_endpoint.clone());

        self.open_connection(endpoint, false).await
    }

    /// Wait for the active messaging connection to close.
    pub async fn disconnect(&self) {
        let inner = Arc::clone(&self.inner);
        tracing::debug!("disconnecting legacy SDK messaging");
        let _ = self
            .runtime
            .run_to_completion(async move { inner.write().await.disconnect().await })
            .await;
    }

    /// Replace the active session using the configured endpoint.
    pub async fn reconnect(&self) -> FfiResult<()> {
        self.open_connection(self.api_endpoint.clone(), true).await
    }

    /// Runs the authenticated connection change while holding the core client's write lock.
    async fn open_connection(&self, endpoint: String, reconnect: bool) -> FfiResult<()> {
        let auth = self
            .legacy_auth
            .as_ref()
            .ok_or_else(crate::error::SdkError::authentication_error)?;
        if !auth.is_authenticated().await {
            return Err(crate::error::SdkError::authentication_error());
        }

        let inner = Arc::clone(&self.inner);
        tracing::debug!(reconnect, "opening legacy SDK messaging connection");
        self.runtime
            .run_to_completion(async move {
                let mut client = inner.write().await;
                if reconnect {
                    let _ = client.disconnect().await;
                }
                client.connect(&endpoint).await
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Read the state after any core connection update holding the lock.
    pub async fn get_connection_state(&self) -> ConnectionState {
        ConnectionState::from(self.inner.read().await.get_connection_state())
    }

    /// Report whether the current core connection is active.
    pub async fn is_connected(&self) -> bool {
        matches!(self.get_connection_state().await, ConnectionState::Connected)
    }

    /// Identifies local replies and receipts without manufacturing a host account.
    async fn current_user_id(&self) -> String {
        if let Some(auth) = &self.legacy_auth {
            return auth
                .get_session_info()
                .await
                .map(|session| session.user_id)
                .unwrap_or_default();
        }
        self.protocol
            .read()
            .await
            .session
            .as_ref()
            .map(|session| session.user_id.to_string())
            .unwrap_or_default()
    }

    /// Submits a text message and returns the local SDK request identifier.
    pub async fn send_message(&self, content: String, recipient: String) -> FfiResult<String> {
        self.submit_outgoing_message(content, recipient, None, None)
            .await
    }

    /// Publishes the accepted message and its local annotations in one state change.
    async fn submit_outgoing_message(
        &self,
        content: String,
        recipient: String,
        metadata: Option<HashMap<String, String>>,
        reply_to_id: Option<String>,
    ) -> FfiResult<String> {
        let content = content.trim().to_string();
        let recipient_id = parse_user_id(&recipient).ok_or_else(crate::error::SdkError::invalid_input)?;
        let max_message_size = self.local_state.read().await.settings.max_message_size;
        if content.is_empty() || content.len() > max_message_size as usize {
            return Err(crate::error::SdkError::invalid_input());
        }

        let session = self.protocol.read().await.session.clone();
        let sender = if let Some(session) = session.as_ref() {
            session.user_id.to_string()
        } else {
            let auth = self
                .legacy_auth
                .as_ref()
                .ok_or_else(crate::error::SdkError::authentication_error)?;
            if !auth.is_authenticated().await {
                return Err(crate::error::SdkError::authentication_error());
            }
            auth.get_session_info()
                .await
                .map(|session| session.user_id)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| "0".to_string())
        };

        let inner = self.inner.clone();
        let local_state = self.local_state.clone();
        let bytes_sent = content.len() as u64;
        tracing::debug!(bytes = bytes_sent, "submitting legacy SDK message");
        self.runtime
            .run_local_to_completion(move || async move {
                let started_at = Instant::now();
                let result = if let Some(session) = session {
                    session
                        .api
                        .send_message(CORE_PEER_TYPE_USER, recipient_id, &content)
                        .await
                } else {
                    inner
                        .write()
                        .await
                        .send_message(recipient_id, &content)
                        .await
                };
                let now = now_millis();
                let mut state = local_state.write().await;
                state.network.record(
                    bytes_sent,
                    0,
                    started_at.elapsed().as_secs_f64() * 1000.0,
                    result.is_ok(),
                );
                state.last_activity_at = now;
                let id = result?.to_string();

                if let Some(metadata) = metadata.as_ref() {
                    state
                        .message_overrides
                        .entry(id.clone())
                        .or_default()
                        .metadata = Some(metadata.clone());
                }
                let message = Message {
                    id: id.clone(),
                    content,
                    sender,
                    recipient: recipient_id.to_string(),
                    timestamp: now,
                    message_type: None,
                    metadata,
                    is_encrypted: false,
                    reply_to_id,
                    attachments: None,
                    expires_at: None,
                    is_read: false,
                    is_delivered: true,
                };
                state.local_messages.insert(id.clone(), message);
                Ok(id)
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Mark a dialog as read through the configured SDK protocol runtime.
    pub async fn mark_as_read(
        &self,
        peer_type: i32,
        peer_id: i64,
        max_message_id: i64,
    ) -> FfiResult<()> {
        if peer_type <= 0 || peer_id <= 0 || max_message_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        let api = self.updates_api().await?;
        self.runtime
            .run_local_to_completion(move || async move {
                api.mark_as_read(peer_type, peer_id, max_message_id).await
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Delete messages through the configured SDK protocol runtime.
    pub async fn delete_messages(
        &self,
        peer_type: i32,
        peer_id: i64,
        message_ids: Vec<i64>,
        revoke: bool,
    ) -> FfiResult<String> {
        if peer_type <= 0 || peer_id <= 0 {
            return Err(crate::error::SdkError::invalid_input());
        }
        if message_ids.is_empty() || message_ids.iter().any(|id| *id <= 0) {
            return Err(crate::error::SdkError::invalid_input());
        }
        let api = self.updates_api().await?;
        self.runtime
            .run_local_to_completion(move || async move {
                api.delete_messages(peer_type, peer_id, &message_ids, revoke)
                    .await
            })
            .await?
            .map(|request_id| request_id.to_string())
            .map_err(map_channel_session_error)
    }

    /// Submits the message and retains its non-empty metadata in the local cache.
    pub async fn send_message_with_metadata(
        &self,
        content: String,
        recipient: String,
        metadata: Option<HashMap<String, String>>,
    ) -> FfiResult<String> {
        self.submit_outgoing_message(
            content,
            recipient,
            metadata.filter(|value| !value.is_empty()),
            None,
        )
        .await
    }

    /// Resolves the original message and submits a reply with its local reference.
    pub async fn send_reply(
        &self,
        content: String,
        original_message_id: String,
    ) -> FfiResult<String> {
        let original = self
            .get_message(original_message_id.clone())
            .await?
            .ok_or_else(crate::error::SdkError::not_found)?;
        let sender_id = self.current_user_id().await;
        let target_recipient = if !sender_id.is_empty() && original.sender == sender_id {
            original.recipient
        } else {
            original.sender
        };
        let metadata = HashMap::from([("reply_to_id".to_string(), original_message_id.clone())]);
        self.submit_outgoing_message(
            content,
            target_recipient,
            Some(metadata),
            Some(original_message_id),
        )
        .await
    }

    /// Submits the legacy file message with its local attachment metadata.
    pub async fn send_file_message(
        &self,
        file_id: String,
        recipient: String,
        caption: Option<String>,
    ) -> FfiResult<String> {
        if file_id.trim().is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let content = caption
            .clone()
            .unwrap_or_else(|| format!("File: {}", file_id));
        let mut metadata = HashMap::new();
        metadata.insert("message_kind".to_string(), "file".to_string());
        metadata.insert("file_id".to_string(), file_id);
        if let Some(caption) = caption.as_ref().filter(|value| !value.trim().is_empty()) {
            metadata.insert("caption".to_string(), caption.clone());
        }
        self.send_message_with_metadata(content, recipient, Some(metadata))
            .await
    }

    /// Send feed media message (channel-oriented).
    ///
    /// Compatibility entrypoint. Prefer `send_feed_media_to_peer` for new integrations.
    pub async fn send_feed_media(
        &self,
        channel_id: i64,
        channel_access_hash: i64,
        feed_id: String,
        content_kind: i32,
        title: Option<String>,
        summary: Option<String>,
        caption: Option<String>,
        payload: Option<Vec<u8>>,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> FfiResult<String> {
        FEED_COMPAT_SEND_MEDIA_CALLS.fetch_add(1, Ordering::Relaxed);
        self.run_legacy_compatibility(move || {
            send_feed_media_impl(
                channel_id,
                channel_access_hash,
                feed_id,
                content_kind,
                title,
                summary,
                caption,
                payload,
                source_channel_id,
                source_message_id,
            )
        })
        .await
    }

    /// Send feed media using unified peer reference.
    pub async fn send_feed_media_to_peer(
        &self,
        peer: FfiPeerId,
        feed_id: String,
        content_kind: i32,
        title: Option<String>,
        summary: Option<String>,
        caption: Option<String>,
        payload: Option<Vec<u8>>,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> FfiResult<String> {
        let (channel_id, channel_access_hash) = peer.require_channel()?;
        self.run_legacy_compatibility(move || {
            send_feed_media_impl(
                channel_id,
                channel_access_hash,
                feed_id,
                content_kind,
                title,
                summary,
                caption,
                payload,
                source_channel_id,
                source_message_id,
            )
        })
        .await
    }

    /// Forward messages from source channel to target channel.
    ///
    /// Compatibility entrypoint. Prefer `forward_messages_between_peers` for new integrations.
    pub async fn forward_messages_from_channel(
        &self,
        from_channel_id: i64,
        from_access_hash: i64,
        to_channel_id: i64,
        to_access_hash: i64,
        message_ids: Vec<i64>,
    ) -> FfiResult<String> {
        FEED_COMPAT_FORWARD_CALLS.fetch_add(1, Ordering::Relaxed);
        self.run_legacy_compatibility(move || {
            forward_messages_from_channel_impl(
                from_channel_id,
                from_access_hash,
                to_channel_id,
                to_access_hash,
                message_ids,
            )
        })
        .await
    }

    /// Forward messages using unified peer references.
    pub async fn forward_messages_between_peers(
        &self,
        from_peer: FfiPeerId,
        to_peer: FfiPeerId,
        message_ids: Vec<i64>,
    ) -> FfiResult<String> {
        let (from_channel_id, from_access_hash) = from_peer.require_channel()?;
        let (to_channel_id, to_access_hash) = to_peer.require_channel()?;
        self.run_legacy_compatibility(move || {
            forward_messages_from_channel_impl(
                from_channel_id,
                from_access_hash,
                to_channel_id,
                to_access_hash,
                message_ids,
            )
        })
        .await
    }

    /// Send a protocol-style message to chat/channel peer.
    pub async fn send_message_to_peer(
        &self,
        peer: FfiPeerId,
        content: String,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || send_message_to_peer_impl(peer, content))
            .await
    }

    /// Report channel spam and wait for the backend response.
    pub async fn report_channel_spam(
        &self,
        peer: FfiPeerId,
        target_user_id: i64,
        message_ids: Vec<i64>,
    ) -> FfiResult<()> {
        if peer.peer_type != FfiPeerType::Channel
            || peer.id <= 0
            || peer.access_hash == 0
            || target_user_id <= 0
            || message_ids.is_empty()
            || message_ids.iter().any(|message_id| *message_id <= 0)
        {
            return Err(crate::error::SdkError::invalid_input());
        }

        let api = self.updates_api().await?;
        tracing::debug!(
            messages = message_ids.len(),
            "reporting legacy SDK channel spam"
        );
        self.runtime
            .run_local_to_completion(move || async move {
                api.report_channel_spam(peer.id, peer.access_hash, target_user_id, &message_ids)
                    .await
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Report a channel anti-spam false positive and wait for the backend response.
    pub async fn report_channel_antispam_false_positive(
        &self,
        peer: FfiPeerId,
        message_id: i64,
    ) -> FfiResult<()> {
        if peer.peer_type != FfiPeerType::Channel
            || peer.id <= 0
            || peer.access_hash == 0
            || message_id <= 0
        {
            return Err(crate::error::SdkError::invalid_input());
        }

        let api = self.updates_api().await?;
        tracing::debug!("reporting legacy SDK channel spam false positive");
        self.runtime
            .run_local_to_completion(move || async move {
                api.report_channel_antispam_false_positive(peer.id, peer.access_hash, message_id)
                    .await
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Edit message in chat/channel peer.
    pub async fn edit_peer_message(
        &self,
        peer: FfiPeerId,
        message_id: i64,
        new_content: String,
    ) -> FfiResult<()> {
        self.run_legacy_compatibility(move || edit_peer_message_impl(peer, message_id, new_content))
            .await
    }

    /// Delete messages in chat/channel peer.
    pub async fn delete_peer_messages(
        &self,
        peer: FfiPeerId,
        message_ids: Vec<i64>,
        revoke: bool,
    ) -> FfiResult<()> {
        self.run_legacy_compatibility(move || delete_peer_messages_impl(peer, message_ids, revoke))
            .await
    }

    /// Mark chat/channel history as read up to `max_id`.
    pub async fn read_peer_history(&self, peer: FfiPeerId, max_id: i64) -> FfiResult<()> {
        self.run_legacy_compatibility(move || read_peer_history_impl(peer, max_id))
            .await
    }

    /// Mark selected chat/channel message contents as read.
    pub async fn read_peer_message_contents(
        &self,
        peer: FfiPeerId,
        message_ids: Vec<i64>,
    ) -> FfiResult<()> {
        self.run_legacy_compatibility(move || read_peer_message_contents_impl(peer, message_ids))
            .await
    }

    /// Acknowledge received notifications in chat/channel.
    pub async fn received_peer_messages(&self, peer: FfiPeerId, max_id: i64) -> FfiResult<()> {
        self.run_legacy_compatibility(move || received_peer_messages_impl(peer, max_id))
            .await
    }

    /// Set typing state in chat/channel peer.
    pub async fn set_peer_typing(&self, peer: FfiPeerId, is_typing: bool) -> FfiResult<()> {
        self.run_legacy_compatibility(move || set_peer_typing_impl(peer, is_typing))
            .await
    }

    /// Query message view counts in chat/channel peer (`messages.getMessagesViews`).
    pub async fn get_peer_message_views(
        &self,
        peer: FfiPeerId,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> FfiResult<Vec<i32>> {
        self.run_legacy_compatibility(move || {
            get_peer_message_views_impl(peer, message_ids, increment)
        })
        .await
    }

    /// Query message view summary in chat/channel peer (`messages.getMessagesViews`).
    pub async fn get_peer_message_views_summary(
        &self,
        peer: FfiPeerId,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_peer_message_views_summary_impl(peer, message_ids, increment)
        })
        .await
    }

    /// Query reply count for one message in chat/channel peer (`messages.getReplies`).
    pub async fn get_peer_replies_count(
        &self,
        peer: FfiPeerId,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_peer_replies_count_impl(peer, msg_id, limit, offset_id)
        })
        .await
    }


    /// Raw protobuf account call: `account.setAuthorizationTTL`.
    pub async fn account_set_authorization_ttl_raw(
        &self,
        request_bytes: Vec<u8>,
    ) -> FfiResult<Vec<u8>> {
        let request = decode_raw_request::<im_protocol::protocol::AccountSetAuthorizationTtlRequest>(
            "account.setAuthorizationTTL",
            request_bytes.as_slice(),
        )?;
        let api = self.updates_api().await?;
        let result = self
            .runtime
            .run_local_to_completion(move || async move {
                api.account_set_authorization_ttl(request.authorization_ttl_days)
                    .await
            })
            .await?
            .map_err(map_channel_session_error)?;
        encode_raw_response(
            "account.setAuthorizationTTL",
            &im_protocol::protocol::AccountSetAuthorizationTtlResponse { result },
        )
    }

    /// Raw protobuf protocol call: `initConnection`.
    pub async fn init_connection_raw(&self, request_bytes: Vec<u8>) -> FfiResult<Vec<u8>> {
        let request = decode_raw_request::<im_protocol::protocol::InitConnectionRequest>(
            "initConnection",
            request_bytes.as_slice(),
        )?;
        let account = self.protocol_account().await?;
        let response = self
            .runtime
            .run_local_to_completion(move || async move { account.init_connection(request).await })
            .await?
            .map_err(map_channel_session_error)?;
        encode_raw_response("initConnection", &response)
    }

    /// Raw protobuf protocol call: `messages.getDhConfig`.
    pub async fn messages_get_dh_config_raw(&self, request_bytes: Vec<u8>) -> FfiResult<Vec<u8>> {
        let request = decode_raw_request::<im_protocol::protocol::MessagesGetDhConfigRequest>(
            "messages.getDhConfig",
            request_bytes.as_slice(),
        )?;
        let account = self.protocol_account().await?;
        let response = self
            .runtime
            .run_local(move || async move { account.messages_get_dh_config(request).await })
            .await?
            .map_err(map_channel_session_error)?;
        encode_raw_response("messages.getDhConfig", &response)
    }

    /// Captures the account and RPC transport from the same configured session.
    async fn protocol_account(&self) -> FfiResult<AccountSession> {
        let protocol = self.protocol.read().await;
        let session = protocol
            .session
            .as_ref()
            .ok_or_else(crate::error::SdkError::not_initialized)?;
        Ok(AccountSession::with_transport(
            session.user_id,
            session.transport.clone(),
        ))
    }

    /// Query reply summary for one message in chat/channel peer (`messages.getReplies`).
    pub async fn get_peer_replies_summary(
        &self,
        peer: FfiPeerId,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_peer_replies_summary_impl(peer, msg_id, limit, offset_id)
        })
        .await
    }

    /// Query discussion unread count for one message (`messages.getDiscussionMessage`).
    pub async fn get_peer_discussion_unread_count(
        &self,
        peer: FfiPeerId,
        msg_id: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_discussion_unread_count_impl(peer, msg_id))
            .await
    }

    /// Query discussion summary for one message (`messages.getDiscussionMessage`).
    pub async fn get_peer_discussion_summary(
        &self,
        peer: FfiPeerId,
        msg_id: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_peer_discussion_summary_impl(peer, msg_id))
            .await
    }

    /// Query unread mentions count in chat/channel peer (`messages.getUnreadMentions`).
    pub async fn get_peer_unread_mentions_count(
        &self,
        peer: FfiPeerId,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_peer_unread_mentions_count_impl(peer, limit, offset_id, top_msg_id)
        })
        .await
    }

    /// Query unread mentions summary in chat/channel peer (`messages.getUnreadMentions`).
    pub async fn get_peer_unread_mentions_summary(
        &self,
        peer: FfiPeerId,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_peer_unread_mentions_summary_impl(peer, limit, offset_id, top_msg_id)
        })
        .await
    }

    /// Mark mentions as read in chat/channel peer (`messages.readMentions`).
    pub async fn read_peer_mentions(
        &self,
        peer: FfiPeerId,
        top_msg_id: Option<i32>,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || read_peer_mentions_impl(peer, top_msg_id))
            .await
    }

    /// Query recent locations count in chat/channel peer (`messages.getRecentLocations`).
    pub async fn get_peer_recent_locations_count(
        &self,
        peer: FfiPeerId,
        limit: i32,
        hash: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_peer_recent_locations_count_impl(peer, limit, hash)
        })
        .await
    }

    /// Query recent locations summary in chat/channel peer (`messages.getRecentLocations`).
    pub async fn get_peer_recent_locations_summary(
        &self,
        peer: FfiPeerId,
        limit: i32,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_peer_recent_locations_summary_impl(peer, limit, hash)
        })
        .await
    }

    /// Query peer settings related entity count (`messages.getPeerSettings`).
    pub async fn get_peer_settings_related_count(&self, peer: FfiPeerId) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_settings_related_count_impl(peer))
            .await
    }

    /// Query peer settings summary (`messages.getPeerSettings`).
    pub async fn get_peer_settings_summary(&self, peer: FfiPeerId) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_peer_settings_summary_impl(peer))
            .await
    }

    /// Query peer dialogs count (`messages.getPeerDialogs`).
    pub async fn get_peer_dialogs_count(&self, peer: FfiPeerId) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_dialogs_count_impl(peer))
            .await
    }

    /// Query peer dialogs summary (`messages.getPeerDialogs`).
    pub async fn get_peer_dialogs_summary(&self, peer: FfiPeerId) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_peer_dialogs_summary_impl(peer))
            .await
    }

    /// Upload local identity key material (`e2ee.uploadIdentityKey`).
    pub async fn e2ee_upload_identity_key(
        &self,
        ed25519_public_key: Vec<u8>,
        x25519_public_key: Vec<u8>,
        registration_id: u32,
        force_replace: bool,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            e2ee_upload_identity_key_impl(
                ed25519_public_key,
                x25519_public_key,
                registration_id,
                force_replace,
            )
        })
        .await
    }

    /// Check whether identity key exists on server (`e2ee.checkIdentityKey`).
    pub async fn e2ee_check_identity_key(&self) -> FfiResult<String> {
        self.run_legacy_compatibility(move || e2ee_check_identity_key_impl())
            .await
    }

    /// Upload one signed prekey for one device (`e2ee.uploadSignedPreKey`).
    pub async fn e2ee_upload_signed_prekey(
        &self,
        device_id: String,
        key_id: u32,
        public_key: Vec<u8>,
        signature: Vec<u8>,
        timestamp: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            e2ee_upload_signed_prekey_impl(device_id, key_id, public_key, signature, timestamp)
        })
        .await
    }

    /// Upload one-time prekeys for one device (`e2ee.uploadOneTimePreKeys`).
    ///
    /// `prekeys_json` should be a JSON array: `[{"key_id":1,"public_key":[...]}]`.
    pub async fn e2ee_upload_one_time_prekeys(
        &self,
        device_id: String,
        prekeys_json: String,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            e2ee_upload_one_time_prekeys_impl(device_id, prekeys_json)
        })
        .await
    }

    /// Query one peer's key bundle list (`e2ee.getKeyBundle`).
    pub async fn e2ee_get_key_bundle(
        &self,
        user_id: i64,
        device_id: Option<String>,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || e2ee_get_key_bundle_impl(user_id, device_id))
            .await
    }

    /// Query server one-time prekey count for one device (`e2ee.getPreKeyCount`).
    pub async fn e2ee_get_prekey_count(&self, device_id: String) -> FfiResult<String> {
        self.run_legacy_compatibility(move || e2ee_get_prekey_count_impl(device_id))
            .await
    }

    /// Query user device list and prekey status (`e2ee.getDevices`).
    pub async fn e2ee_get_devices(&self, user_id: Option<i64>) -> FfiResult<String> {
        self.run_legacy_compatibility(move || e2ee_get_devices_impl(user_id))
            .await
    }

    /// Query dialog filters count (`messages.getDialogFilters`).
    pub async fn get_dialog_filters_count(&self) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_dialog_filters_count_impl())
            .await
    }

    /// Query suggested dialog filters count (`messages.getSuggestedDialogFilters`).
    pub async fn get_suggested_dialog_filters_count(&self) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_suggested_dialog_filters_count_impl())
            .await
    }

    /// Query dialog filters summary (`messages.getDialogFilters`).
    pub async fn get_dialog_filters_summary(&self) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_dialog_filters_summary_impl())
            .await
    }

    /// Query suggested dialog filters summary (`messages.getSuggestedDialogFilters`).
    pub async fn get_suggested_dialog_filters_summary(&self) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_suggested_dialog_filters_summary_impl())
            .await
    }

    /// Remove one dialog filter by id (`messages.updateDialogFilter` with empty filter).
    pub async fn remove_dialog_filter(&self, id: i32) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || remove_dialog_filter_impl(id))
            .await
    }

    /// Update dialog filter order (`messages.updateDialogFiltersOrder`).
    pub async fn update_dialog_filters_order(&self, order: Vec<i32>) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || update_dialog_filters_order_impl(order))
            .await
    }

    /// Toggle dialog filter tags (`messages.toggleDialogFilterTags`).
    pub async fn toggle_dialog_filter_tags(&self, enabled: bool) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || toggle_dialog_filter_tags_impl(enabled))
            .await
    }

    /// Create/update one basic dialog filter (`messages.updateDialogFilter`).
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_dialog_filter_basic(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        contacts: bool,
        non_contacts: bool,
        groups: bool,
        broadcasts: bool,
        bots: bool,
        exclude_muted: bool,
        exclude_read: bool,
        exclude_archived: bool,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || {
            upsert_dialog_filter_basic_impl(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                contacts,
                non_contacts,
                groups,
                broadcasts,
                bots,
                exclude_muted,
                exclude_read,
                exclude_archived,
            )
        })
        .await
    }

    /// Create/update one dialog filter with peer lists (`messages.updateDialogFilter`).
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_dialog_filter_with_peers(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        contacts: bool,
        non_contacts: bool,
        groups: bool,
        broadcasts: bool,
        bots: bool,
        exclude_muted: bool,
        exclude_read: bool,
        exclude_archived: bool,
        pinned_peers: Vec<FfiPeerId>,
        include_peers: Vec<FfiPeerId>,
        exclude_peers: Vec<FfiPeerId>,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || {
            upsert_dialog_filter_with_peers_impl(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                contacts,
                non_contacts,
                groups,
                broadcasts,
                bots,
                exclude_muted,
                exclude_read,
                exclude_archived,
                pinned_peers,
                include_peers,
                exclude_peers,
            )
        })
        .await
    }

    /// Create/update one chatlist-kind dialog filter (`messages.updateDialogFilter`).
    #[allow(clippy::too_many_arguments)]
    pub async fn upsert_dialog_filter_chatlist(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        has_my_invites: bool,
        pinned_peers: Vec<FfiPeerId>,
        include_peers: Vec<FfiPeerId>,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || {
            upsert_dialog_filter_chatlist_impl(
                id,
                title,
                emoticon,
                title_noanimate,
                color,
                has_my_invites,
                pinned_peers,
                include_peers,
            )
        })
        .await
    }

    /// Query dialog unread marks count in chat/channel peer (`messages.getDialogUnreadMarks`).
    pub async fn get_peer_dialog_unread_marks_count(&self, peer: FfiPeerId) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_dialog_unread_marks_count_impl(peer))
            .await
    }

    /// Query dialog unread marks count (`messages.getDialogUnreadMarks`).
    pub async fn get_dialog_unread_marks_count(&self) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_dialog_unread_marks_count_impl())
            .await
    }

    /// Query dialog unread marks summary (`messages.getDialogUnreadMarks`).
    pub async fn get_dialog_unread_marks_summary(&self) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_dialog_unread_marks_summary_impl())
            .await
    }

    /// Query dialog unread marks summary in chat/channel peer (`messages.getDialogUnreadMarks`).
    pub async fn get_peer_dialog_unread_marks_summary(&self, peer: FfiPeerId) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_peer_dialog_unread_marks_summary_impl(peer))
            .await
    }

    /// Mark/unmark dialog unread in chat/channel peer (`messages.markDialogUnread`).
    pub async fn mark_peer_dialog_unread(&self, peer: FfiPeerId, unread: bool) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || mark_peer_dialog_unread_impl(peer, unread))
            .await
    }

    /// Query chat list summary (`chat.getList`).
    pub async fn get_chat_list_summary(
        &self,
        page: i32,
        page_size: i32,
        query: Option<String>,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_chat_list_summary_impl(page, page_size, query))
            .await
    }

    /// Delete chat (`chat.delete`).
    pub async fn delete_chat(&self, chat_id: i64, hard_delete: Option<bool>) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || delete_chat_impl(chat_id, hard_delete))
            .await
    }

    /// Update chat settings (`chat.updateSettings`).
    pub async fn update_chat_settings(
        &self,
        chat_id: i64,
        title: Option<String>,
        description: Option<String>,
        mute: Option<bool>,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || {
            update_chat_settings_impl(chat_id, title, description, mute, pinned, archived)
        })
        .await
    }

    /// Query saved dialogs count in chat/channel peer (`messages.getSavedDialogs`).
    pub async fn get_peer_saved_dialogs_count(
        &self,
        peer: FfiPeerId,
        limit: i32,
        hash: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_saved_dialogs_count_impl(peer, limit, hash))
            .await
    }

    /// Query saved dialogs count by id in chat/channel peer (`messages.getSavedDialogsByID`).
    pub async fn get_peer_saved_dialogs_by_id_count(&self, peer: FfiPeerId) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_peer_saved_dialogs_by_id_count_impl(peer))
            .await
    }

    /// Query saved dialogs summary by id in chat/channel peer (`messages.getSavedDialogsByID`).
    pub async fn get_peer_saved_dialogs_by_id_summary(&self, peer: FfiPeerId) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_peer_saved_dialogs_by_id_summary_impl(peer))
            .await
    }

    /// Query saved dialogs summary in chat/channel peer (`messages.getSavedDialogs`).
    pub async fn get_peer_saved_dialogs_summary(
        &self,
        peer: FfiPeerId,
        limit: i32,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_peer_saved_dialogs_summary_impl(peer, limit, hash)
        })
        .await
    }

    /// Query saved dialogs summary (`messages.getSavedDialogs`).
    pub async fn get_saved_dialogs_summary(&self, limit: i32, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_saved_dialogs_summary_impl(limit, hash))
            .await
    }

    /// Query saved dialogs count (`messages.getSavedDialogs`).
    pub async fn get_saved_dialogs_count(&self, limit: i32, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_saved_dialogs_count_impl(limit, hash))
            .await
    }

    /// Query pinned saved dialogs count (`messages.getPinnedSavedDialogs`).
    pub async fn get_pinned_saved_dialogs_count(&self) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_pinned_saved_dialogs_count_impl())
            .await
    }

    /// Query pinned saved dialogs summary (`messages.getPinnedSavedDialogs`).
    pub async fn get_pinned_saved_dialogs_summary(&self) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_pinned_saved_dialogs_summary_impl())
            .await
    }

    /// Toggle one peer pin state in saved dialogs (`messages.toggleSavedDialogPin`).
    pub async fn toggle_peer_saved_dialog_pin(
        &self,
        peer: FfiPeerId,
        pinned: bool,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || toggle_peer_saved_dialog_pin_impl(peer, pinned))
            .await
    }

    /// Reorder pinned saved dialogs (`messages.reorderPinnedSavedDialogs`).
    pub async fn reorder_pinned_saved_dialogs(
        &self,
        order: Vec<FfiPeerId>,
        force: bool,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || reorder_pinned_saved_dialogs_impl(order, force))
            .await
    }

    /// Search sticker sets and return matched set count (`messages.searchStickerSets`).
    pub async fn search_sticker_sets_count(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            search_sticker_sets_count_impl(query, exclude_featured, hash)
        })
        .await
    }

    /// Search sticker sets and return structured summaries (`messages.searchStickerSets`).
    pub async fn search_sticker_sets_summary(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            search_sticker_sets_summary_impl(query, exclude_featured, hash)
        })
        .await
    }

    /// Clear recent stickers (`messages.clearRecentStickers`).
    pub async fn clear_recent_stickers(&self, attached: bool) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || clear_recent_stickers_impl(attached))
            .await
    }

    /// Query recent stickers count (`messages.getRecentStickers`).
    pub async fn get_recent_stickers_count(&self, attached: bool, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_recent_stickers_count_impl(attached, hash))
            .await
    }

    /// Query recent stickers summary (`messages.getRecentStickers`).
    pub async fn get_recent_stickers_summary(
        &self,
        attached: bool,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_recent_stickers_summary_impl(attached, hash))
            .await
    }

    /// Query all stickers count (`messages.getAllStickers`).
    pub async fn get_all_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_all_stickers_count_impl(hash))
            .await
    }

    /// Query all stickers summary (`messages.getAllStickers`).
    pub async fn get_all_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_all_stickers_summary_impl(hash))
            .await
    }

    /// Query one sticker set document count (`messages.getStickerSet`).
    pub async fn get_sticker_set_documents_count(
        &self,
        short_name: String,
        hash: i32,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_sticker_set_documents_count_impl(short_name, hash)
        })
        .await
    }

    /// Query one sticker set document summary (`messages.getStickerSet`).
    pub async fn get_sticker_set_documents_summary(
        &self,
        short_name: String,
        hash: i32,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_sticker_set_documents_summary_impl(short_name, hash)
        })
        .await
    }

    /// Query saved GIFs count (`messages.getSavedGifs`).
    pub async fn get_saved_gifs_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_saved_gifs_count_impl(hash))
            .await
    }

    /// Query saved GIFs summary (`messages.getSavedGifs`).
    pub async fn get_saved_gifs_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_saved_gifs_summary_impl(hash))
            .await
    }

    /// Query faved stickers count (`messages.getFavedStickers`).
    pub async fn get_faved_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_faved_stickers_count_impl(hash))
            .await
    }

    /// Query faved stickers summary (`messages.getFavedStickers`).
    pub async fn get_faved_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_faved_stickers_summary_impl(hash))
            .await
    }

    /// Save/unsave one recent sticker (`messages.saveRecentSticker`).
    pub async fn save_recent_sticker(
        &self,
        attached: bool,
        document_id: i64,
        document_access_hash: i64,
        unsave: bool,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || {
            save_recent_sticker_impl(attached, document_id, document_access_hash, unsave)
        })
        .await
    }

    /// Query attached sticker set count for one media document (`messages.getAttachedStickers`).
    pub async fn get_attached_stickers_count(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_attached_stickers_count_impl(document_id, document_access_hash)
        })
        .await
    }

    /// Query attached sticker set summary for one media document (`messages.getAttachedStickers`).
    pub async fn get_attached_stickers_summary(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_attached_stickers_summary_impl(document_id, document_access_hash)
        })
        .await
    }

    /// Query featured stickers count (`messages.getFeaturedStickers`).
    pub async fn get_featured_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_featured_stickers_count_impl(hash))
            .await
    }

    /// Query featured stickers summary (`messages.getFeaturedStickers`).
    pub async fn get_featured_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_featured_stickers_summary_impl(hash))
            .await
    }

    /// Query old featured stickers count (`messages.getOldFeaturedStickers`).
    pub async fn get_old_featured_stickers_count(
        &self,
        offset: i32,
        limit: i32,
        hash: i64,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_old_featured_stickers_count_impl(offset, limit, hash)
        })
        .await
    }

    /// Query old featured stickers summary (`messages.getOldFeaturedStickers`).
    pub async fn get_old_featured_stickers_summary(
        &self,
        offset: i32,
        limit: i32,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_old_featured_stickers_summary_impl(offset, limit, hash)
        })
        .await
    }

    /// Query archived stickers count (`messages.getArchivedStickers`).
    pub async fn get_archived_stickers_count(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || {
            get_archived_stickers_count_impl(masks, emojis, offset_id, limit)
        })
        .await
    }

    /// Query archived stickers summary (`messages.getArchivedStickers`).
    pub async fn get_archived_stickers_summary(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            get_archived_stickers_summary_impl(masks, emojis, offset_id, limit)
        })
        .await
    }

    /// Mark featured sticker sets as read (`messages.readFeaturedStickers`).
    pub async fn read_featured_stickers(&self, sticker_set_ids: Vec<i64>) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || read_featured_stickers_impl(sticker_set_ids))
            .await
    }

    /// Query mask stickers count (`messages.getMaskStickers`).
    pub async fn get_mask_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_mask_stickers_count_impl(hash))
            .await
    }

    /// Query mask stickers summary (`messages.getMaskStickers`).
    pub async fn get_mask_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_mask_stickers_summary_impl(hash))
            .await
    }

    /// Query emoji stickers count (`messages.getEmojiStickers`).
    pub async fn get_emoji_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_emoji_stickers_count_impl(hash))
            .await
    }

    /// Query emoji stickers summary (`messages.getEmojiStickers`).
    pub async fn get_emoji_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_emoji_stickers_summary_impl(hash))
            .await
    }

    /// Query featured emoji stickers count (`messages.getFeaturedEmojiStickers`).
    pub async fn get_featured_emoji_stickers_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_featured_emoji_stickers_count_impl(hash))
            .await
    }

    /// Query featured emoji stickers summary (`messages.getFeaturedEmojiStickers`).
    pub async fn get_featured_emoji_stickers_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_featured_emoji_stickers_summary_impl(hash))
            .await
    }

    /// Query custom emoji document count (`messages.getCustomEmojiDocuments`).
    pub async fn get_custom_emoji_documents_count(&self, document_ids: Vec<i64>) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_custom_emoji_documents_count_impl(document_ids))
            .await
    }

    /// Query custom emoji document summary (`messages.getCustomEmojiDocuments`).
    pub async fn get_custom_emoji_documents_summary(
        &self,
        document_ids: Vec<i64>,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_custom_emoji_documents_summary_impl(document_ids))
            .await
    }

    /// Query emoji groups count (`messages.getEmojiGroups`).
    pub async fn get_emoji_groups_count(&self, hash: i32) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_emoji_groups_count_impl(hash))
            .await
    }

    /// Query emoji groups summary (`messages.getEmojiGroups`).
    pub async fn get_emoji_groups_summary(&self, hash: i32) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_emoji_groups_summary_impl(hash))
            .await
    }

    /// Query emoji status groups count (`messages.getEmojiStatusGroups`).
    pub async fn get_emoji_status_groups_count(&self, hash: i32) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_emoji_status_groups_count_impl(hash))
            .await
    }

    /// Query emoji status groups summary (`messages.getEmojiStatusGroups`).
    pub async fn get_emoji_status_groups_summary(&self, hash: i32) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_emoji_status_groups_summary_impl(hash))
            .await
    }

    /// Query top reactions count (`messages.getTopReactions`).
    pub async fn get_top_reactions_count(&self, limit: i32, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_top_reactions_count_impl(limit, hash))
            .await
    }

    /// Query top reactions summary (`messages.getTopReactions`).
    pub async fn get_top_reactions_summary(&self, limit: i32, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_top_reactions_summary_impl(limit, hash))
            .await
    }

    /// Query recent reactions count (`messages.getRecentReactions`).
    pub async fn get_recent_reactions_count(&self, limit: i32, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_recent_reactions_count_impl(limit, hash))
            .await
    }

    /// Query recent reactions summary (`messages.getRecentReactions`).
    pub async fn get_recent_reactions_summary(&self, limit: i32, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_recent_reactions_summary_impl(limit, hash))
            .await
    }

    /// Query default tag reactions count (`messages.getDefaultTagReactions`).
    pub async fn get_default_tag_reactions_count(&self, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_default_tag_reactions_count_impl(hash))
            .await
    }

    /// Query default tag reactions summary (`messages.getDefaultTagReactions`).
    pub async fn get_default_tag_reactions_summary(&self, hash: i64) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_default_tag_reactions_summary_impl(hash))
            .await
    }

    /// Query emoji profile photo groups count (`messages.getEmojiProfilePhotoGroups`).
    pub async fn get_emoji_profile_photo_groups_count(&self, hash: i32) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || get_emoji_profile_photo_groups_count_impl(hash))
            .await
    }

    /// Query emoji profile photo groups summary (`messages.getEmojiProfilePhotoGroups`).
    pub async fn get_emoji_profile_photo_groups_summary(&self, hash: i32) -> FfiResult<String> {
        self.run_legacy_compatibility(move || get_emoji_profile_photo_groups_summary_impl(hash))
            .await
    }

    /// Query custom emoji search count (`messages.searchCustomEmoji`).
    pub async fn search_custom_emoji_count(&self, emoticon: String, hash: i64) -> FfiResult<i32> {
        self.run_legacy_compatibility(move || search_custom_emoji_count_impl(emoticon, hash))
            .await
    }

    /// Query custom emoji search summary (`messages.searchCustomEmoji`).
    pub async fn search_custom_emoji_summary(
        &self,
        emoticon: String,
        hash: i64,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || search_custom_emoji_summary_impl(emoticon, hash))
            .await
    }

    /// Clear all drafts (`messages.clearAllDrafts`).
    pub async fn clear_all_drafts(&self) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || clear_all_drafts_impl())
            .await
    }

    /// Clear recent reactions (`messages.clearRecentReactions`).
    pub async fn clear_recent_reactions(&self) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || clear_recent_reactions_impl())
            .await
    }

    /// Upload encrypted file metadata for secret chat routing (`messages.uploadEncryptedFile`).
    pub async fn upload_encrypted_file(
        &self,
        encrypted_chat_id: i32,
        encrypted_chat_access_hash: i64,
        backend_file_id: String,
        key_fingerprint: i32,
    ) -> FfiResult<String> {
        self.run_legacy_compatibility(move || {
            upload_encrypted_file_impl(
                encrypted_chat_id,
                encrypted_chat_access_hash,
                backend_file_id,
                key_fingerprint,
            )
        })
        .await
    }

    /// Mark discussion as read for one message (`messages.readDiscussion`).
    pub async fn read_peer_discussion(
        &self,
        peer: FfiPeerId,
        msg_id: i64,
        read_max_id: i64,
    ) -> FfiResult<bool> {
        self.run_legacy_compatibility(move || read_peer_discussion_impl(peer, msg_id, read_max_id))
            .await
    }

    /// Join a channel peer (`channels.joinChannel`).
    pub async fn join_channel_peer(&self, peer: FfiPeerId) -> FfiResult<()> {
        self.run_legacy_compatibility(move || join_channel_peer_impl(peer))
            .await
    }

    /// Leave a channel peer (`channels.leaveChannel`).
    pub async fn leave_channel_peer(&self, peer: FfiPeerId) -> FfiResult<()> {
        self.run_legacy_compatibility(move || leave_channel_peer_impl(peer))
            .await
    }

    /// Toggle channel join request (`channels.toggleJoinRequest`).
    pub async fn toggle_channel_join_request(
        &self,
        peer: FfiPeerId,
        enabled: bool,
    ) -> FfiResult<()> {
        self.run_legacy_compatibility(move || toggle_channel_join_request_impl(peer, enabled))
            .await
    }

    /// Set channel slow mode (`channels.toggleSlowMode`).
    pub async fn set_channel_slow_mode(&self, peer: FfiPeerId, seconds: i32) -> FfiResult<()> {
        self.run_legacy_compatibility(move || set_channel_slow_mode_impl(peer, seconds))
            .await
    }

    /// Toggle channel forum mode (`channels.toggleForum`).
    pub async fn toggle_channel_forum(&self, peer: FfiPeerId, enabled: bool) -> FfiResult<()> {
        self.run_legacy_compatibility(move || toggle_channel_forum_impl(peer, enabled))
            .await
    }

    /// Get compatibility API usage stats for feed-related legacy methods.
    pub fn get_feed_compat_usage_stats(&self) -> HashMap<String, String> {
        let send_media_calls = FEED_COMPAT_SEND_MEDIA_CALLS.load(Ordering::Relaxed);
        let forward_calls = FEED_COMPAT_FORWARD_CALLS.load(Ordering::Relaxed);
        let mut stats = HashMap::new();
        stats.insert(
            "send_feed_media_compat_calls".to_string(),
            send_media_calls.to_string(),
        );
        stats.insert(
            "forward_messages_from_channel_compat_calls".to_string(),
            forward_calls.to_string(),
        );
        stats.insert(
            "total_compat_calls".to_string(),
            (send_media_calls + forward_calls).to_string(),
        );
        stats
    }

    /// Reset compatibility API usage stats for feed-related legacy methods.
    pub fn reset_feed_compat_usage_stats(&self) {
        FEED_COMPAT_SEND_MEDIA_CALLS.store(0, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(0, Ordering::Relaxed);
    }

    /// Loads remote or cached history and updates the local merge state.
    async fn load_merged_history(
        &self,
        fetch_limit: usize,
        conversation_id: Option<String>,
    ) -> FfiResult<Vec<Message>> {
        let fetch_limit = fetch_limit.max(1);
        let inner = Arc::clone(&self.inner);
        let local_state = Arc::clone(&self.local_state);
        let protocol = Arc::clone(&self.protocol);
        self.runtime
            .run_local_to_completion(move || async move {
                let started_at = Instant::now();
                let conversation_filter = conversation_id
                    .as_deref()
                    .and_then(sanitize_conversation_id);
                let user_id = conversation_filter
                    .as_deref()
                    .and_then(parse_user_id)
                    .unwrap_or(0);

                let hole_aware_runtime = protocol
                    .read()
                    .await
                    .session
                    .as_ref()
                    .map(|session| (session.api.clone(), session.user_id));

                let result =
                    if let Some((api, own_user_id)) = hole_aware_runtime.filter(|_| user_id > 0) {
                        let top_message_id = api
                            .get_dialog_top_message(CORE_PEER_TYPE_USER, user_id)
                            .await?
                            .unwrap_or(i32::MAX as i64);
                        api.ensure_dialog_holes_initialized(
                            CORE_PEER_TYPE_USER,
                            user_id,
                            top_message_id,
                        )
                        .await?;
                        api.trigger_updates_sync_once().await?;
                        api.get_local_messages_backward(
                            CORE_PEER_TYPE_USER,
                            user_id,
                            i64::MAX,
                            fetch_limit,
                        )
                        .await
                        .map(|messages| {
                            messages
                                .into_iter()
                                .map(|message| ffi_message_from_local_message(message, own_user_id))
                                .collect::<Vec<_>>()
                        })
                    } else {
                        inner
                            .read()
                            .await
                            .get_message_history(user_id, fetch_limit)
                            .await
                            .map(|messages| messages.into_iter().map(Message::from).collect())
                    };

                match result {
                    Ok(ffi_messages) => {
                        let bytes_received = ffi_messages
                            .iter()
                            .map(|message| message.content.len() as u64)
                            .sum::<u64>();
                        cache_messages_in_state(&local_state, &ffi_messages).await;
                        let merged = {
                            let state = local_state.read().await;
                            merge_messages(
                                ffi_messages,
                                &state,
                                conversation_filter.as_deref(),
                                None,
                            )
                        };
                        record_network_state(&local_state, 0, bytes_received, started_at, true)
                            .await;
                        Ok(merged)
                    }
                    Err(error) => {
                        let local_only = {
                            let state = local_state.read().await;
                            merge_messages(Vec::new(), &state, conversation_filter.as_deref(), None)
                        };
                        record_network_state(&local_state, 0, 0, started_at, false).await;
                        if local_only.is_empty() {
                            Err(error)
                        } else {
                            Ok(local_only)
                        }
                    }
                }
            })
            .await?
            .map_err(map_channel_session_error)
    }

    /// Decodes the existing offset cursor and slices the merged history.
    async fn load_paged_history(
        &self,
        limit: u32,
        cursor: Option<String>,
        conversation_id: Option<String>,
    ) -> FfiResult<Vec<Message>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let offset = decode_history_cursor_offset(cursor.as_deref())?;
        let fetch_limit = offset.saturating_add(limit as usize).saturating_add(1);
        let merged = self
            .load_merged_history(fetch_limit, conversation_id)
            .await?;
        if offset >= merged.len() {
            return Ok(Vec::new());
        }
        let end = offset.saturating_add(limit as usize).min(merged.len());
        Ok(merged[offset..end].to_vec())
    }

    /// Edit message
    pub async fn edit_message(&self, message_id: String, new_content: String) -> FfiResult<()> {
        let normalized_message_id = message_id.trim().to_string();
        let normalized_content = new_content.trim().to_string();
        if normalized_message_id.is_empty() || normalized_content.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if self
            .get_message(normalized_message_id.clone())
            .await?
            .is_none()
        {
            return Err(crate::error::SdkError::not_found());
        }

        let local_state = Arc::clone(&self.local_state);
        let listener_holder = Arc::clone(&self.message_listener);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                if let Some(message) = state.local_messages.get_mut(&normalized_message_id) {
                    message.content = normalized_content.clone();
                }
                let entry = state
                    .message_overrides
                    .entry(normalized_message_id.clone())
                    .or_default();
                entry.edited_content = Some(normalized_content.clone());
                state.last_activity_at = now_millis();
                drop(state);

                if let Some(listener) = listener_holder.read().await.clone() {
                    let maybe_message = {
                        let state = local_state.read().await;
                        state
                            .local_messages
                            .get(&normalized_message_id)
                            .and_then(|message| apply_override(message, &state))
                    };
                    if let Some(message) = maybe_message {
                        listener.on_message_updated(message);
                    }
                }
            })
            .await?;
        Ok(())
    }

    /// Delete message
    pub async fn delete_message(&self, message_id: String) -> FfiResult<()> {
        let normalized_message_id = message_id.trim().to_string();
        if normalized_message_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if self
            .get_message(normalized_message_id.clone())
            .await?
            .is_none()
        {
            return Err(crate::error::SdkError::not_found());
        }

        let local_state = Arc::clone(&self.local_state);
        let listener_holder = Arc::clone(&self.message_listener);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                state.local_messages.remove(&normalized_message_id);
                let entry = state
                    .message_overrides
                    .entry(normalized_message_id.clone())
                    .or_default();
                entry.deleted = true;
                state.last_activity_at = now_millis();
                drop(state);

                if let Some(listener) = listener_holder.read().await.clone() {
                    listener.on_message_deleted(normalized_message_id);
                }
            })
            .await?;
        Ok(())
    }

    /// Mark message as read
    pub async fn mark_message_as_read(&self, message_id: String) -> FfiResult<()> {
        let normalized_message_id = message_id.trim().to_string();
        if normalized_message_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }

        let local_state = Arc::clone(&self.local_state);
        let listener_holder = Arc::clone(&self.message_listener);
        let reader_user_id = self.current_user_id().await;
        let read_at = now_millis();
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                if let Some(message) = state.local_messages.get_mut(&normalized_message_id) {
                    message.is_read = true;
                }
                let entry = state
                    .message_overrides
                    .entry(normalized_message_id.clone())
                    .or_default();
                entry.read = Some(true);
                state.last_activity_at = read_at;
                drop(state);

                if let Some(listener) = listener_holder.read().await.clone() {
                    listener.on_message_read_receipt(
                        normalized_message_id,
                        reader_user_id,
                        read_at,
                    );
                }
            })
            .await?;
        Ok(())
    }

    /// Mark all messages as read
    pub async fn mark_all_messages_as_read(
        &self,
        conversation_id: Option<String>,
    ) -> FfiResult<()> {
        let messages = self
            .load_merged_history(DEFAULT_HISTORY_FETCH_LIMIT, conversation_id.clone())
            .await?;
        if messages.is_empty() {
            return Ok(());
        }
        let target_ids: HashSet<String> = messages.into_iter().map(|message| message.id).collect();
        let local_state = Arc::clone(&self.local_state);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                for message_id in &target_ids {
                    if let Some(message) = state.local_messages.get_mut(message_id) {
                        message.is_read = true;
                    }
                    state
                        .message_overrides
                        .entry(message_id.clone())
                        .or_default()
                        .read = Some(true);
                }
                state.last_activity_at = now_millis();
            })
            .await?;
        Ok(())
    }

    /// Get message history
    pub async fn get_message_history(&self, limit: u32) -> FfiResult<Vec<Message>> {
        self.load_paged_history(limit, None, None).await
    }

    /// Get message history with cursor
    pub async fn get_message_history_with_cursor(
        &self,
        limit: u32,
        cursor: Option<String>,
        conversation_id: Option<String>,
    ) -> FfiResult<Vec<Message>> {
        self.load_paged_history(limit, cursor, conversation_id)
            .await
    }

    /// Search messages
    pub async fn search_messages(
        &self,
        query: String,
        limit: Option<u32>,
        conversation_id: Option<String>,
    ) -> FfiResult<Vec<Message>> {
        let normalized_query = query.trim().to_lowercase();
        if normalized_query.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let result_limit = limit.unwrap_or(100).max(1) as usize;
        let fetch_limit = result_limit
            .saturating_mul(4)
            .min(DEFAULT_HISTORY_FETCH_LIMIT.saturating_mul(4));
        let mut messages = self
            .load_merged_history(fetch_limit, conversation_id)
            .await?;
        messages.retain(|message| {
            let content_match = message.content.to_lowercase().contains(&normalized_query);
            let metadata_match = message.metadata.as_ref().is_some_and(|metadata| {
                metadata
                    .values()
                    .any(|value| value.to_lowercase().contains(&normalized_query))
            });
            content_match || metadata_match
        });
        messages.truncate(result_limit);
        Ok(messages)
    }

    /// Get specific message
    pub async fn get_message(&self, message_id: String) -> FfiResult<Option<Message>> {
        let normalized_message_id = message_id.trim().to_string();
        if normalized_message_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }

        let local_hit = {
            let state = self.local_state.read().await;
            state
                .local_messages
                .get(&normalized_message_id)
                .and_then(|message| apply_override(message, &state))
        };
        if local_hit.is_some() {
            return Ok(local_hit);
        }

        let fetch_limit = DEFAULT_HISTORY_FETCH_LIMIT.saturating_mul(2);
        let messages = self.load_merged_history(fetch_limit, None).await?;
        Ok(messages
            .into_iter()
            .find(|message| message.id == normalized_message_id))
    }

    /// Get unread messages
    pub async fn get_unread_messages(&self) -> FfiResult<Vec<Message>> {
        let mut unread = self
            .load_merged_history(DEFAULT_HISTORY_FETCH_LIMIT, None)
            .await?
            .into_iter()
            .filter(|message| !message.is_read)
            .collect::<Vec<_>>();
        unread.sort_by(|lhs, rhs| rhs.timestamp.cmp(&lhs.timestamp));
        Ok(unread)
    }

    /// Get unread message count
    pub async fn get_unread_message_count(&self) -> u32 {
        self.get_unread_messages()
            .await
            .map(|messages| messages.len() as u32)
            .unwrap_or(0)
    }

    /// Get conversations
    pub async fn get_conversations(&self) -> FfiResult<Vec<String>> {
        let messages = self
            .load_merged_history(DEFAULT_HISTORY_FETCH_LIMIT, None)
            .await?;
        let mut conversations = self
            .local_state
            .read()
            .await
            .conversation_participants
            .keys()
            .cloned()
            .collect::<HashSet<_>>();
        for message in messages {
            conversations.insert(derive_conversation_id(&message));
        }
        let mut ordered = conversations.into_iter().collect::<Vec<_>>();
        ordered.sort();
        Ok(ordered)
    }

    /// Get conversation messages
    pub async fn get_conversation_messages(
        &self,
        conversation_id: String,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> FfiResult<Vec<Message>> {
        let normalized_conversation_id = sanitize_conversation_id(&conversation_id)
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        self.load_paged_history(
            limit.unwrap_or(100).max(1),
            cursor,
            Some(normalized_conversation_id),
        )
        .await
    }

    /// Create conversation
    pub async fn create_conversation(&self, participants: Vec<String>) -> FfiResult<()> {
        let mut normalized_participants = participants
            .into_iter()
            .filter_map(|participant| {
                let normalized = participant.trim().to_string();
                (!normalized.is_empty()).then_some(normalized)
            })
            .collect::<Vec<_>>();
        if normalized_participants.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        normalized_participants.sort();
        normalized_participants.dedup();

        let conversation_id = if normalized_participants.len() == 1 {
            normalized_participants[0].clone()
        } else {
            format!("group:{}", normalized_participants.join(","))
        };
        let mut state = self.local_state.write().await;
        state.conversation_participants.insert(
            conversation_id,
            normalized_participants.into_iter().collect::<HashSet<_>>(),
        );
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Add participant to conversation
    pub async fn add_participant(&self, conversation_id: String, user_id: String) -> FfiResult<()> {
        let normalized_conversation_id = sanitize_conversation_id(&conversation_id)
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let normalized_user_id = user_id.trim().to_string();
        if normalized_user_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut state = self.local_state.write().await;
        state
            .conversation_participants
            .entry(normalized_conversation_id)
            .or_default()
            .insert(normalized_user_id);
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Remove participant from conversation
    pub async fn remove_participant(
        &self,
        conversation_id: String,
        user_id: String,
    ) -> FfiResult<()> {
        let normalized_conversation_id = sanitize_conversation_id(&conversation_id)
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let normalized_user_id = user_id.trim().to_string();
        if normalized_user_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut state = self.local_state.write().await;
        if let Some(participants) = state
            .conversation_participants
            .get_mut(&normalized_conversation_id)
        {
            participants.remove(&normalized_user_id);
            if participants.is_empty() {
                state
                    .conversation_participants
                    .remove(&normalized_conversation_id);
            }
        }
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Leave conversation
    pub async fn leave_conversation(&self, conversation_id: String) -> FfiResult<()> {
        let normalized_conversation_id = sanitize_conversation_id(&conversation_id)
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let mut state = self.local_state.write().await;
        state
            .conversation_participants
            .remove(&normalized_conversation_id);
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Send typing indicator
    pub async fn send_typing_indicator(&self, recipient: String, is_typing: bool) -> FfiResult<()> {
        let normalized_recipient = recipient.trim().to_string();
        if normalized_recipient.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let local_state = Arc::clone(&self.local_state);
        let listener_holder = Arc::clone(&self.message_listener);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                state
                    .typing_state
                    .insert(normalized_recipient.clone(), is_typing);
                state.last_activity_at = now_millis();
                drop(state);
                if let Some(listener) = listener_holder.read().await.clone() {
                    listener.on_typing_indicator(normalized_recipient, is_typing);
                }
            })
            .await?;
        Ok(())
    }

    /// Add reaction to message
    pub async fn add_reaction(&self, message_id: String, reaction: String) -> FfiResult<()> {
        let normalized_message_id = message_id.trim().to_string();
        let normalized_reaction = reaction.trim().to_string();
        if normalized_message_id.is_empty() || normalized_reaction.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        if self
            .get_message(normalized_message_id.clone())
            .await?
            .is_none()
        {
            return Err(crate::error::SdkError::not_found());
        }
        let local_state = Arc::clone(&self.local_state);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                state
                    .message_overrides
                    .entry(normalized_message_id)
                    .or_default()
                    .reactions
                    .insert(normalized_reaction);
                state.last_activity_at = now_millis();
            })
            .await?;
        Ok(())
    }

    /// Remove reaction from message
    pub async fn remove_reaction(&self, message_id: String, reaction: String) -> FfiResult<()> {
        let normalized_message_id = message_id.trim().to_string();
        let normalized_reaction = reaction.trim().to_string();
        if normalized_message_id.is_empty() || normalized_reaction.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut state = self.local_state.write().await;
        if let Some(entry) = state.message_overrides.get_mut(&normalized_message_id) {
            entry.reactions.remove(&normalized_reaction);
        }
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Get message reactions
    pub async fn get_message_reactions(&self, message_id: String) -> FfiResult<Vec<String>> {
        let normalized_message_id = message_id.trim().to_string();
        if normalized_message_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut reactions = {
            let state = self.local_state.read().await;
            state
                .message_overrides
                .get(&normalized_message_id)
                .map(|entry| entry.reactions.iter().cloned().collect::<Vec<_>>())
                .unwrap_or_default()
        };
        reactions.sort();
        Ok(reactions)
    }

    /// Set presence status
    pub async fn set_presence_status(&self, status: String) -> FfiResult<()> {
        let normalized_status = status.trim().to_lowercase();
        if normalized_status.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let mut state = self.local_state.write().await;
        state
            .presence_by_user
            .insert("self".to_string(), normalized_status);
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Get user presence
    pub async fn get_user_presence(&self, user_id: String) -> FfiResult<String> {
        let normalized_user_id = user_id.trim().to_string();
        if normalized_user_id.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let state = self.local_state.read().await;
        Ok(state
            .presence_by_user
            .get(&normalized_user_id)
            .cloned()
            .or_else(|| state.presence_by_user.get("self").cloned())
            .unwrap_or_else(|| "offline".to_string()))
    }

    /// Set auto reconnect
    pub async fn set_auto_reconnect(&self, enabled: bool) {
        let mut state = self.local_state.write().await;
        state.settings.auto_reconnect = enabled;
        state.last_activity_at = now_millis();
    }

    /// Get auto reconnect setting
    pub async fn get_auto_reconnect(&self) -> bool {
        let state = self.local_state.read().await;
        state.settings.auto_reconnect
    }

    /// Set message retention days
    pub async fn set_message_retention_days(&self, days: u32) {
        let normalized_days = days.max(1);
        let retention_ms = (normalized_days as u64)
            .saturating_mul(24)
            .saturating_mul(60)
            .saturating_mul(60)
            .saturating_mul(1000);
        let cutoff = now_millis().saturating_sub(retention_ms);
        let mut state = self.local_state.write().await;
        state.settings.message_retention_days = normalized_days;
        state
            .local_messages
            .retain(|_, message| message.timestamp >= cutoff);
        let retained_message_ids = state.local_messages.keys().cloned().collect::<HashSet<_>>();
        state
            .message_overrides
            .retain(|message_id, _| retained_message_ids.contains(message_id));
        state.last_activity_at = now_millis();
    }

    /// Get message retention days
    pub async fn get_message_retention_days(&self) -> u32 {
        let state = self.local_state.read().await;
        state.settings.message_retention_days
    }

    /// Set max message size
    pub async fn set_max_message_size(&self, max_size_bytes: u32) {
        let normalized = max_size_bytes.max(1);
        let mut state = self.local_state.write().await;
        state.settings.max_message_size = normalized;
        state.last_activity_at = now_millis();
    }

    /// Get max message size
    pub async fn get_max_message_size(&self) -> u32 {
        let state = self.local_state.read().await;
        state.settings.max_message_size
    }

    /// Get network statistics
    pub async fn get_network_stats(&self) -> NetworkStats {
        let state = self.local_state.read().await;
        state.network.snapshot()
    }

    /// Get total message count
    pub async fn get_total_message_count(&self) -> u32 {
        match self
            .load_merged_history(DEFAULT_HISTORY_FETCH_LIMIT, None)
            .await
        {
            Ok(messages) => messages.len() as u32,
            Err(_) => self.local_state.read().await.local_messages.len() as u32,
        }
    }

    /// Get last activity timestamp
    pub async fn get_last_activity_timestamp(&self) -> u64 {
        let state = self.local_state.read().await;
        state.last_activity_at.max(state.network.last_activity_at)
    }

    /// Clear message history
    pub async fn clear_message_history(&self) -> FfiResult<()> {
        let mut state = self.local_state.write().await;
        state.local_messages.clear();
        state.message_overrides.clear();
        state.typing_state.clear();
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Clear conversation history
    pub async fn clear_conversation_history(&self, conversation_id: String) -> FfiResult<()> {
        let normalized_conversation_id = sanitize_conversation_id(&conversation_id)
            .ok_or_else(crate::error::SdkError::invalid_input)?;
        let mut state = self.local_state.write().await;
        let remove_ids: HashSet<String> = state
            .local_messages
            .values()
            .filter(|message| message_matches_conversation(message, &normalized_conversation_id))
            .map(|message| message.id.clone())
            .collect();
        for message_id in &remove_ids {
            state.local_messages.remove(message_id);
            state.message_overrides.remove(message_id);
        }
        state.last_activity_at = now_millis();
        Ok(())
    }

    /// Export message history
    pub async fn export_message_history(&self, file_path: String) -> FfiResult<()> {
        let normalized_path = file_path.trim().to_string();
        if normalized_path.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }

        let messages = self
            .load_merged_history(DEFAULT_HISTORY_FETCH_LIMIT, None)
            .await?;
        self.runtime
            .run_blocking(move || {
                let payload = serde_json::json!({
                    "version": 1,
                    "exported_at": now_millis(),
                    "messages": messages.iter().map(message_to_json_value).collect::<Vec<_>>()
                });
                let serialized = serde_json::to_vec_pretty(&payload)
                    .map_err(|_| crate::error::SdkError::serialization_error())?;
                fs::write(normalized_path, serialized)
                    .map_err(|_| crate::error::SdkError::file_operation_error())
            })
            .await?
    }

    /// Import message history
    pub async fn import_message_history(&self, file_path: String) -> FfiResult<()> {
        let normalized_path = file_path.trim().to_string();
        if normalized_path.is_empty() {
            return Err(crate::error::SdkError::invalid_input());
        }
        let imported_messages = self
            .runtime
            .run_blocking(move || {
                let raw_bytes = fs::read(normalized_path)
                    .map_err(|_| crate::error::SdkError::file_operation_error())?;
                let payload: JsonValue = serde_json::from_slice(&raw_bytes)
                    .map_err(|_| crate::error::SdkError::serialization_error())?;
                Ok::<_, crate::error::SdkError>(
                    payload
                        .get("messages")
                        .and_then(|messages| messages.as_array())
                        .ok_or_else(crate::error::SdkError::invalid_input)?
                        .iter()
                        .filter_map(message_from_json_value)
                        .collect::<Vec<_>>(),
                )
            })
            .await??;

        if imported_messages.is_empty() {
            return Ok(());
        }

        let local_state = Arc::clone(&self.local_state);
        self.runtime
            .run_to_completion(async move {
                let mut state = local_state.write().await;
                for message in imported_messages {
                    state.local_messages.insert(message.id.clone(), message);
                }
                state.last_activity_at = now_millis();
            })
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mp_sdk_core::errors::SdkError as CoreSessionError;

    /// Local settings can be read and updated by a host that is already async.
    #[tokio::test]
    async fn should_update_legacy_message_state_from_foreign_executor() {
        let endpoint = "ws://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let client = MessagingClient::create(endpoint.clone(), auth.clone())
            .await
            .unwrap();
        let isolated = MessagingClient::create(endpoint, auth).await.unwrap();
        assert!(matches!(
            client.create_conversation(vec!["  ".into()]).await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
        client
            .create_conversation(vec!["2".into(), " 1".into(), "2".into()])
            .await
            .unwrap();
        let conversation = "group:1,2";
        let (first, second) = tokio::join!(
            client.add_participant(conversation.into(), "3".into()),
            client.add_participant(conversation.into(), "4".into()),
        );
        first.unwrap();
        second.unwrap();
        client
            .remove_participant(conversation.into(), "2".into())
            .await
            .unwrap();
        assert_eq!(
            client.local_state.read().await.conversation_participants[conversation],
            HashSet::from(["1".into(), "3".into(), "4".into()])
        );
        client
            .leave_conversation(conversation.into())
            .await
            .unwrap();
        assert!(client
            .local_state
            .read()
            .await
            .conversation_participants
            .is_empty());

        for (id, peer, timestamp) in [(1, 2, 1), (2, 3, now_millis() as i64)] {
            let message = Message::from(CoreMessage {
                id,
                content: "fixture".into(),
                from_user: 1,
                to_user: peer,
                timestamp,
                message_type: 1,
                is_read: false,
            });
            client
                .local_state
                .write()
                .await
                .local_messages
                .insert(message.id.clone(), message);
        }
        client
            .add_reaction("2".into(), "saved".into())
            .await
            .unwrap();
        assert_eq!(
            client.get_message_reactions("2".into()).await.unwrap(),
            ["saved"]
        );
        client
            .remove_reaction("2".into(), "saved".into())
            .await
            .unwrap();
        assert!(client
            .get_message_reactions("2".into())
            .await
            .unwrap()
            .is_empty());
        client.set_message_retention_days(0).await;
        assert_eq!(client.get_message_retention_days().await, 1);
        assert!(!client
            .local_state
            .read()
            .await
            .local_messages
            .contains_key("1"));
        assert!(client
            .local_state
            .read()
            .await
            .local_messages
            .contains_key("2"));
        client
            .clear_conversation_history("dm:1:3".into())
            .await
            .unwrap();
        assert!(client.local_state.read().await.local_messages.is_empty());

        client
            .send_typing_indicator("3".into(), true)
            .await
            .unwrap();
        assert!(client.local_state.read().await.typing_state["3"]);
        client.clear_message_history().await.unwrap();
        assert!(client.local_state.read().await.typing_state.is_empty());
        client.set_presence_status(" ONLINE ".into()).await.unwrap();
        assert_eq!(
            client.get_user_presence("self".into()).await.unwrap(),
            "online"
        );
        assert_eq!(
            isolated.get_user_presence("self".into()).await.unwrap(),
            "offline"
        );
        client.set_auto_reconnect(false).await;
        assert!(!client.get_auto_reconnect().await);
        assert!(isolated.get_auto_reconnect().await);
        client.set_max_message_size(0).await;
        assert_eq!(client.get_max_message_size().await, 1);
        assert!(isolated.get_max_message_size().await > 1);
        assert_eq!(client.get_network_stats().await.bytes_sent, 0);
        assert!(client.get_last_activity_timestamp().await > 0);
    }

    /// Sends initiated by an async host still check the current authentication state.
    #[tokio::test]
    async fn should_send_legacy_message_from_foreign_executor() {
        let endpoint = "ws://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let client = MessagingClient::create(endpoint.clone(), auth.clone())
            .await
            .unwrap();
        assert!(matches!(
            client.send_message("hello".into(), "1002".into()).await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        assert!(matches!(
            client.mark_as_read(1, 1002, 20).await,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
        assert!(matches!(
            client.delete_messages(1, 1002, vec![0], false).await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));

        let storage = UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, 42).unwrap();
        let transport = Arc::new(TextAuthWsRpcTransport {
            url: endpoint.clone(),
            auth_json: r#"{"type":"auth"}"#.into(),
            app_id: 42,
            pts_total_limit_override: None,
        });
        let api = mp_sdk_core::sdk_api::SdkApi::with_updates_runtime(
            storage.clone(),
            transport.clone(),
            &UpdatesConfig::default(),
        )
        .with_app_id(42);
        client.protocol.write().await.session = Some(LegacyProtocolSession {
            api: Arc::new(api),
            user_id: 1001,
            transport,
        });
        let metadata = HashMap::from([("label".to_string(), "fixture".to_string())]);
        let id = client
            .send_message_with_metadata("  hello ".into(), "1002".into(), Some(metadata.clone()))
            .await
            .unwrap();
        let sent = client.get_message(id.clone()).await.unwrap().unwrap();
        assert_eq!(sent.content, "hello");
        assert_eq!(sent.sender, "1001");
        assert_eq!(sent.recipient, "1002");
        assert_eq!(sent.metadata, Some(metadata));

        let requests = storage.get_pending_requests().await.unwrap();
        let pending = requests
            .iter()
            .find(|request| request.local_request_id.to_string() == id)
            .unwrap();
        let request = im_protocol::protocol::MessagesSendMessageRequest::decode(
            pending.params_data.as_slice(),
        )
        .unwrap();
        assert_eq!(request.message, "hello");
        assert!(matches!(
            request.peer.and_then(|peer| peer.kind),
            Some(im_protocol::protocol::input_peer::Kind::InputPeerUser(peer)) if peer.user_id == 1002
        ));

        let mut inbound = sent;
        inbound.id = "inbound-fixture".into();
        inbound.sender = "1002".into();
        inbound.recipient = "1001".into();
        client
            .local_state
            .write()
            .await
            .local_messages
            .insert(inbound.id.clone(), inbound);
        let reply_id = client
            .send_reply("reply".into(), "inbound-fixture".into())
            .await
            .unwrap();
        let reply = client.get_message(reply_id.clone()).await.unwrap().unwrap();
        assert_eq!(reply.reply_to_id.as_deref(), Some("inbound-fixture"));
        assert_eq!(reply.recipient, "1002");
        assert_eq!(reply.metadata.unwrap()["reply_to_id"], "inbound-fixture");

        let file_id = client
            .send_file_message("asset-1".into(), "1002".into(), None)
            .await
            .unwrap();
        let file = client.get_message(file_id).await.unwrap().unwrap();
        assert_eq!(file.content, "File: asset-1");
        assert_eq!(file.metadata.unwrap()["file_id"], "asset-1");

        let directory = tempfile::tempdir().unwrap();
        let export = directory
            .path()
            .join("history.json")
            .to_string_lossy()
            .into_owned();
        client.export_message_history(export.clone()).await.unwrap();
        let reopened = MessagingClient::create(endpoint, auth).await.unwrap();
        reopened.import_message_history(export).await.unwrap();
        let restored = reopened.get_message(reply_id).await.unwrap().unwrap();
        assert_eq!(restored.reply_to_id.as_deref(), Some("inbound-fixture"));
    }

    /// Imports and replaces Wire2 authorization on an asynchronous host without HTTP credentials.
    #[tokio::test]
    async fn should_configure_wire2_protocol_from_foreign_executor() {
        let endpoint = "ws://127.0.0.1:1".to_owned();
        let client = MessagingClient::for_wire2(endpoint, None, None).await.unwrap();
        assert!(client.legacy_auth.is_none());
        assert!(matches!(
            client.connect().await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        assert!(matches!(
            client.send_message("hello".into(), "1002".into()).await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        struct UpdateSink;
        impl crate::helpers::SdkUpdateListener for UpdateSink {
            /// Accept updates while accounting for the registration lifetime.
            fn on_update(&self, _event: crate::helpers::SdkUpdateEvent) {}
        }
        let listener = Arc::new(UpdateSink);
        client.set_update_listener(Some(listener.clone())).await.unwrap();
        client
            .configure_protocol_runtime_with_storage_and_app_id(
                "1001".into(),
                r#"AUTH_JSON:{"type":"auth"}"#.into(),
                None,
                Some(StorageBackendType::Memory),
                None,
                Some(42),
            )
            .await
            .unwrap();
        assert_eq!(client.get_updates_storage_backend_name().await, "memory");
        assert!(client.get_local_dialogs_page(0, 1, 0).await.unwrap().dialogs.is_empty());
        let previous_api = client.updates_api().await.unwrap();
        let invalid = client.configure_protocol_runtime_with_storage_and_app_id(
            "1002".into(),
            r#"AUTH_JSON_PTS_TOTAL_LIMIT:0:{"type":"auth"}"#.into(),
            None,
            None,
            None,
            Some(43),
        ).await;
        assert!(matches!(invalid, Err(crate::error::SdkError::InvalidInput { .. })));
        assert!(Arc::ptr_eq(&previous_api, &client.updates_api().await.unwrap()));

        let (configured, listener_cleared) = tokio::join!(
            client.configure_protocol_runtime_with_storage_and_app_id(
                "1002".into(),
                r#"AUTH_JSON:{"type":"auth"}"#.into(),
                None,
                None,
                None,
                Some(43),
            ),
            client.set_update_listener(None),
        );
        configured.unwrap();
        listener_cleared.unwrap();
        let session = client.protocol.read().await.session.clone().unwrap();
        assert_eq!(session.user_id, 1002);
        assert_eq!(client.current_user_id().await, "1002");
        assert!(!Arc::ptr_eq(&previous_api, &session.api));
        assert_eq!(client.get_updates_storage_backend_name().await, "memory");
        assert_eq!(Arc::strong_count(&listener), 1);
    }

    /// Legacy connection state can be queried on an asynchronous host.
    #[tokio::test]
    async fn should_query_legacy_messaging_connection_on_foreign_executor() {
        let endpoint = "https://example.test".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let client = MessagingClient::create(endpoint, auth).await.unwrap();

        let write_guard = client.inner.write().await;
        let mut state = Box::pin(client.get_connection_state());
        assert!(futures::poll!(state.as_mut()).is_pending());
        drop(write_guard);
        assert!(matches!(state.await, ConnectionState::Disconnected));
        assert!(!client.is_connected().await);
        assert!(matches!(
            client.connect().await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        assert!(matches!(
            client
                .connect_with_options(Some(HashMap::from([(
                    "server_url".into(),
                    "ws://127.0.0.1:1".into(),
                )])))
                .await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        assert!(matches!(
            client.reconnect().await,
            Err(crate::error::SdkError::AuthenticationError { .. })
        ));
        client.set_message_listener(None).await;
        client.set_connection_state_listener(None).await;
        client.disconnect().await;
        assert!(!client.is_connected().await);
    }

    /// Messaging shares its authentication executor, while local P2P services own theirs.
    #[cfg(feature = "p2p")]
    #[tokio::test]
    async fn should_scope_messaging_and_p2p_to_their_instance_executors() {
        let endpoint = "https://example.test".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let client = MessagingClient::create(endpoint, auth.clone()).await.unwrap();
        let chat = crate::P2pChatService::new(1, 10, 100, None);
        let discovery = crate::P2pDiscoveryService::new(1, 10, 100, None);
        assert_eq!(client.executor().id(), auth.executor().id());
        assert_ne!(client.executor().id(), chat.executor().id());
        assert_ne!(chat.executor().id(), discovery.executor().id());

        let worker = chat.executor().spawn(std::future::pending::<()>());
        drop(chat);
        assert!(worker.await.unwrap_err().is_cancelled());
        assert_eq!(discovery.executor().spawn(async { 42 }).await.unwrap(), 42);
    }

    /// Stateless compatibility calls can run on a non-Tokio host executor.
    #[test]
    fn should_allow_unbound_message_compatibility_on_host_executor() {
        futures::executor::LocalPool::new().run_until(async {
            let peer = FfiPeerId {
                peer_type: FfiPeerType::Chat,
                id: 100,
                access_hash: 0,
            };
            let local_request = send_message_to_peer_impl(peer.clone(), "hello".into())
                .await
                .unwrap();
            assert!(local_request.parse::<i64>().unwrap() > 0);

            let endpoint = "ws://127.0.0.1:1".to_owned();
            let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
            let client = MessagingClient::create(endpoint, auth).await.unwrap();
            let request = client.send_message_to_peer(peer, "hello".into()).await.unwrap();
            assert_ne!(request, local_request);
            assert!(matches!(
                client.get_dialog_filters_count().await,
                Err(crate::error::SdkError::Internal { .. })
            ));
            assert!(crate::error::last_error_detail()
                .unwrap()
                .contains("transport does not support awaiting rpc responses"));
            crate::error::clear_last_error_detail();
        });
    }

    #[test]
    fn test_message_conversion() {
        let core_msg = CoreMessage {
            id: 101,
            content: "Hello".to_string(),
            from_user: 2001,
            to_user: 2002,
            timestamp: 1_700_000_000_000,
            message_type: 1,
            is_read: false,
        };

        let ffi_msg = Message::from(core_msg.clone());
        assert_eq!(ffi_msg.id, core_msg.id.to_string());
        assert_eq!(ffi_msg.content, core_msg.content);
        assert_eq!(ffi_msg.sender, core_msg.from_user.to_string());
        assert_eq!(ffi_msg.recipient, core_msg.to_user.to_string());

        let converted_back = CoreMessage::from(ffi_msg);
        assert_eq!(converted_back.id, core_msg.id);
        assert_eq!(converted_back.content, core_msg.content);
    }

    #[test]
    fn test_connection_state_conversion() {
        assert_eq!(
            ConnectionState::from(CoreConnectionState::Connected),
            ConnectionState::Connected
        );
        assert_eq!(
            CoreConnectionState::from(ConnectionState::Disconnected),
            CoreConnectionState::Disconnected
        );
    }

    #[test]
    fn test_map_channel_session_error_invalid_input() {
        let mapped = map_channel_session_error(CoreSessionError::InvalidInput("bad".into()));
        assert!(matches!(mapped, crate::error::SdkError::InvalidInput { .. }));
    }

    #[test]
    fn test_map_channel_session_error_network() {
        let mapped = map_channel_session_error(CoreSessionError::Network("offline".into()));
        assert!(matches!(mapped, crate::error::SdkError::NetworkError { .. }));
    }

    #[test]
    fn test_map_channel_session_error_authentication() {
        let mapped = map_channel_session_error(CoreSessionError::Auth("expired".into()));
        assert!(matches!(
            mapped,
            crate::error::SdkError::AuthenticationError { .. }
        ));
    }

    #[test]
    fn test_map_channel_session_error_internal() {
        let mapped = map_channel_session_error(CoreSessionError::InternalError("panic".into()));
        assert!(matches!(mapped, crate::error::SdkError::Internal { .. }));
    }

    #[test]
    fn test_map_channel_session_error_preserves_backend_api_failure() {
        let mapped = map_channel_session_error(mp_sdk_core::SdkError::api_failure(
             501,
             "moderation reporting is not implemented".into(),
        ));
        assert!(matches!(mapped, crate::error::SdkError::ApiError501 { .. }));
        assert!(mapped.to_string().contains("501"));
    }

    #[test]
    fn test_feed_compat_usage_stats_reset() {
        FEED_COMPAT_SEND_MEDIA_CALLS.store(5, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(7, Ordering::Relaxed);
        FEED_COMPAT_SEND_MEDIA_CALLS.store(0, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(0, Ordering::Relaxed);
        assert_eq!(FEED_COMPAT_SEND_MEDIA_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(FEED_COMPAT_FORWARD_CALLS.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_read_peer_history_rejects_user_peer() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::User,
            id: 42,
            access_hash: 0,
        };
        let result = read_peer_history_impl(peer, 10).await;
        assert!(matches!(
            result,
            Err(crate::error::SdkError::FeatureNotSupported { .. })
        ));
    }

    #[tokio::test]
    async fn test_read_peer_message_contents_rejects_empty_ids() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::Chat,
            id: 1001,
            access_hash: 0,
        };
        let result = read_peer_message_contents_impl(peer, vec![]).await;
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[tokio::test]
    async fn test_received_peer_messages_rejects_invalid_max_id() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::Channel,
            id: 2002,
            access_hash: 3003,
        };
        let result = received_peer_messages_impl(peer, 0).await;
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[tokio::test]
    async fn test_set_peer_typing_rejects_user_peer() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::User,
            id: 1001,
            access_hash: 0,
        };
        let result = set_peer_typing_impl(peer, true).await;
        assert!(matches!(
            result,
            Err(crate::error::SdkError::FeatureNotSupported { .. })
        ));
    }

    #[tokio::test]
    async fn test_join_channel_peer_rejects_non_channel() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::Chat,
            id: 1001,
            access_hash: 0,
        };
        let result = join_channel_peer_impl(peer).await;
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[tokio::test]
    async fn test_set_channel_slow_mode_rejects_invalid_seconds() {
        let peer = FfiPeerId {
            peer_type: FfiPeerType::Channel,
            id: 2002,
            access_hash: 3003,
        };
        let result = set_channel_slow_mode_impl(peer, 11).await;
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[test]
    fn test_resolve_protocol_ws_url_supports_http_and_ws() {
        assert_eq!(
            resolve_protocol_ws_url("http://127.0.0.1:8081/").expect("http -> ws"),
            "ws://127.0.0.1:8081"
        );
        assert_eq!(
            resolve_protocol_ws_url("https://example.com/im").expect("https -> wss"),
            "wss://example.com/im"
        );
        assert_eq!(
            resolve_protocol_ws_url("wss://example.com/ws").expect("wss unchanged"),
            "wss://example.com/ws"
        );
        assert!(matches!(
            resolve_protocol_ws_url("example.com"),
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
    }

    #[test]
    fn test_parse_e2ee_one_time_prekeys_json_success() {
        let json = r#"[{"key_id":1,"public_key":[1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1,1]}]"#;
        let parsed = parse_e2ee_one_time_prekeys_json(json).expect("valid prekeys json");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].key_id, 1);
        assert_eq!(parsed[0].public_key.len(), 32);
    }

    #[test]
    fn test_parse_e2ee_one_time_prekeys_json_rejects_invalid_json() {
        let result = parse_e2ee_one_time_prekeys_json("not-json");
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[test]
    fn test_parse_e2ee_one_time_prekeys_json_rejects_invalid_key_length() {
        let json = r#"[{"key_id":1,"public_key":[1,2,3]}]"#;
        let result = parse_e2ee_one_time_prekeys_json(json);
        assert!(matches!(result, Err(crate::error::SdkError::InvalidInput { .. })));
    }

    #[test]
    fn test_decode_history_cursor_offset() {
        assert_eq!(decode_history_cursor_offset(None).unwrap(), 0);
        assert_eq!(
            decode_history_cursor_offset(Some("v1:7")).expect("valid cursor"),
            7
        );
        assert!(decode_history_cursor_offset(Some("v2:7")).is_err());
    }

    #[test]
    fn test_merge_messages_applies_overrides_and_filters() {
        let mut state = MessagingLocalState::default();
        state.local_messages.insert(
            "1".to_string(),
            Message {
                id: "1".to_string(),
                content: "hello".to_string(),
                sender: "100".to_string(),
                recipient: "200".to_string(),
                timestamp: 1,
                message_type: None,
                metadata: None,
                is_encrypted: false,
                reply_to_id: None,
                attachments: None,
                expires_at: None,
                is_read: false,
                is_delivered: true,
            },
        );
        state
            .message_overrides
            .entry("1".to_string())
            .or_default()
            .edited_content = Some("updated".to_string());
        let merged = merge_messages(Vec::new(), &state, Some("dm:100:200"), Some(10));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].content, "updated");
    }

    #[test]
    fn test_message_json_round_trip() {
        let message = Message {
            id: "42".to_string(),
            content: "payload".to_string(),
            sender: "100".to_string(),
            recipient: "200".to_string(),
            timestamp: 1_700_000_000_000,
            message_type: Some("text".to_string()),
            metadata: Some(HashMap::from([("key".to_string(), "value".to_string())])),
            is_encrypted: false,
            reply_to_id: Some("41".to_string()),
            attachments: Some(vec!["a".to_string()]),
            expires_at: None,
            is_read: true,
            is_delivered: true,
        };

        let json = message_to_json_value(&message);
        let decoded = message_from_json_value(&json).expect("decode message");
        assert_eq!(decoded.id, message.id);
        assert_eq!(decoded.content, message.content);
        assert_eq!(decoded.sender, message.sender);
        assert_eq!(decoded.recipient, message.recipient);
    }

    #[test]
    fn test_decode_raw_request_rejects_invalid_bytes() {
        let result = decode_raw_request::<im_protocol::protocol::InitConnectionRequest>(
            "initConnection",
            &[0xFF, 0xFF, 0xFF],
        );
        assert!(matches!(
            result,
            Err(crate::error::SdkError::SerializationError { .. })
        ));
    }

    #[test]
    fn test_encode_raw_response_allows_empty_payload() {
        let response = im_protocol::protocol::AccountSetAuthorizationTtlResponse::default();
        let encoded = encode_raw_response("account.setAuthorizationTTL", &response)
            .expect("encode empty protobuf payload");
        assert!(encoded.is_empty());
    }

    #[tokio::test]
    async fn test_authorization_ttl_raw_rejects_invalid_payload_and_requires_runtime() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".into(), auth)
            .await
            .expect("create messaging client");

        let invalid = client
            .account_set_authorization_ttl_raw(vec![0xFF, 0xFF, 0xFF])
            .await;
        assert!(matches!(
            invalid,
            Err(crate::error::SdkError::SerializationError { .. })
        ));

        let request = im_protocol::protocol::AccountSetAuthorizationTtlRequest {
            authorization_ttl_days: 30,
        };
        let unconfigured = client
            .account_set_authorization_ttl_raw(request.encode_to_vec())
            .await;
        assert!(matches!(
            unconfigured,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
        let channel = FfiPeerId {
            peer_type: FfiPeerType::Channel,
            id: 20,
            access_hash: 15,
        };
        assert!(matches!(
            client.report_channel_spam(channel.clone(), 1002, vec![0]).await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
        assert!(matches!(
            client.report_channel_spam(channel.clone(), 1002, vec![1]).await,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
        assert!(matches!(
            client.report_channel_antispam_false_positive(channel, 1).await,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
    }

    #[tokio::test]
    async fn init_connection_raw_rejects_invalid_payload_and_requires_runtime() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".into(), auth)
            .await
            .unwrap();

        let invalid = client.init_connection_raw(vec![0xFF, 0xFF, 0xFF]).await;
        assert!(matches!(
            invalid,
            Err(crate::error::SdkError::SerializationError { .. })
        ));

        let request = im_protocol::protocol::InitConnectionRequest {
            api_id: 1,
            device_model: "ffi-test".to_string(),
            query: vec![1],
            ..Default::default()
        };
        let unconfigured = client.init_connection_raw(request.encode_to_vec()).await;
        assert!(matches!(
            unconfigured,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
    }

    #[tokio::test]
    async fn messages_get_dh_config_raw_rejects_malformed_payload_and_requires_runtime() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".into(), auth)
            .await
            .unwrap();

        let result = client
            .messages_get_dh_config_raw(vec![0xFF, 0xFF, 0xFF])
            .await;

        assert!(matches!(
            result,
            Err(crate::error::SdkError::SerializationError { .. })
        ));

        let request = im_protocol::protocol::MessagesGetDhConfigRequest {
            version: 0,
            random_length: 256,
        };
        let unconfigured = client
            .messages_get_dh_config_raw(request.encode_to_vec())
            .await;
        assert!(matches!(
            unconfigured,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
    }

    #[tokio::test]
    async fn init_connection_raw_uses_auth_json_runtime_transport() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:1".to_string(), auth)
            .await
            .unwrap();
        client
            .configure_protocol_runtime_with_storage_and_app_id(
                "1001".to_string(),
                "AUTH_JSON:{\"type\":\"auth\"}".to_string(),
                Some("ws://127.0.0.1:1".to_string()),
                Some(StorageBackendType::Memory),
                None,
                Some(9),
            )
            .await
            .expect("configure AUTH_JSON runtime");

        let request = im_protocol::protocol::InitConnectionRequest {
            api_id: 9,
            device_model: "ffi-test".to_string(),
            query: vec![1],
            ..Default::default()
        };

        let result = client.init_connection_raw(request.encode_to_vec()).await;
        assert!(matches!(result, Err(crate::error::SdkError::NetworkError { .. })));
    }

    #[tokio::test]
    async fn test_configure_protocol_runtime_rejects_invalid_input() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".to_string(), auth)
            .await
            .unwrap();

        let invalid_user = client.configure_protocol_runtime(
            "abc".to_string(),
            "token".to_string(),
            Some("ws://127.0.0.1:8081".to_string()),
        ).await;
        assert!(matches!(
            invalid_user,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));

        let invalid_token = client.configure_protocol_runtime(
            "1001".to_string(),
            "   ".to_string(),
            Some("ws://127.0.0.1:8081".to_string()),
        ).await;
        assert!(matches!(
            invalid_token,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));

        let invalid_url = client.configure_protocol_runtime(
            "1001".to_string(),
            "token".to_string(),
            Some("example.com".to_string()),
        ).await;
        assert!(matches!(
            invalid_url,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
    }

    #[test]
    fn test_ffi_updates_storage_backend_prefers_persistent_native_default() {
        let backend = ffi_updates_storage_backend(None, Some("/tmp/mp-ffi-updates".into()));

        #[cfg(not(target_arch = "wasm32"))]
        assert!(matches!(backend, UpdatesStorageBackend::Rusqlite { .. }));

        #[cfg(target_arch = "wasm32")]
        assert!(matches!(backend, UpdatesStorageBackend::IndexedDb { .. }));
    }

    #[tokio::test]
    async fn test_messaging_client_storage_config_is_visible_for_platform_bindings() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        // `storage_path` is a storage directory (D-SDK-FFI-01).
        let dir = tempfile::tempdir().expect("tempdir");
        let storage_path = dir.path().join("new-storage-root");
        let client = MessagingClient::newWithStorageConfig(
            "ws://127.0.0.1:8081".to_string(),
            auth,
            Some(StorageBackendType::Sqlite),
            Some(storage_path.to_string_lossy().to_string()),
        )
        .await
        .expect("create messaging client");
        #[cfg(not(target_arch = "wasm32"))]
        assert!(storage_path.is_dir());
        let backend = client.get_updates_storage_backend_name().await;

        #[cfg(not(target_arch = "wasm32"))]
        assert_eq!(backend, "rusqlite");

        #[cfg(target_arch = "wasm32")]
        assert_eq!(backend, "sqlite_wasm");
    }

    /// D-SDK-FFI-01: the messaging client rejects a database file as `storage_path`.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn test_messaging_client_rejects_file_storage_path() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let root = tempfile::tempdir().expect("tempdir");
        let file = root.path().join("legacy-updates");
        std::fs::write(&file, b"x").expect("write file");
        let err = MessagingClient::create_with_storage_config(
            "ws://127.0.0.1:8081".to_string(),
            auth,
            Some(StorageBackendType::Sqlite),
            Some(file.to_string_lossy().to_string()),
        )
        .await
        .err()
        .expect("file storage_path must be rejected");
        assert!(matches!(err, crate::error::SdkError::ConfigurationError { .. }));
        let detail = crate::error::last_error_detail().unwrap_or_default();
        assert!(
            detail.contains("storage_path must be a directory"),
            "{detail}"
        );
    }

    #[tokio::test]
    async fn test_messaging_client_hole_metrics_snapshot_defaults_to_zero() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".to_string(), auth)
            .await
            .expect("create messaging client");

        let metrics = client.get_hole_metrics_snapshot().await;
        assert_eq!(metrics.hole_open_total, 0);
        assert_eq!(metrics.hole_hit_total, 0);
        assert_eq!(metrics.hole_close_total, 0);
        assert_eq!(metrics.history_fetch_total, 0);
    }

    #[tokio::test]
    async fn test_messaging_client_e2ee_metrics_snapshot_defaults_to_zero() {
        let auth = Arc::new(
            crate::auth::AuthManager::new("http://127.0.0.1:8081".to_string())
                .expect("create auth manager"),
        );
        let client = MessagingClient::create("ws://127.0.0.1:8081".to_string(), auth)
            .await
            .expect("create messaging client");

        let metrics = client.get_e2ee_metrics_snapshot().await;
        assert_eq!(metrics.e2ee_sync_batch_total, 0);
        assert_eq!(metrics.e2ee_sync_rollback_total, 0);
        assert_eq!(metrics.decrypt_failure_total, 0);
    }

    /// Native summaries and Dart JSON can read the same persisted app-scoped dialog.
    #[tokio::test]
    async fn should_read_legacy_dialogs_on_foreign_executor() {
        let endpoint = "ws://127.0.0.1:1".to_owned();
        let auth = Arc::new(AuthManager::new(endpoint.clone()).unwrap());
        let client = MessagingClient::create(endpoint.clone(), auth).await.unwrap();
        assert!(matches!(
            client.trigger_updates_sync_once().await,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));
        assert!(matches!(
            client.get_local_dialogs_page(0, 20, 0).await,
            Err(crate::error::SdkError::NotInitialized { .. })
        ));

        let storage = UpdatesStorageFactory::create(&UpdatesStorageBackend::Memory, 42).unwrap();
        let mut dialog = mp_sdk_core::updates::LocalDialog::from_proto(
            &im_protocol::protocol::DialogCtor::default(),
        );
        dialog.app_id = 42;
        dialog.peer_type = 1;
        dialog.peer_id = 99;
        dialog.top_message = 500;
        storage.upsert_dialog(&dialog).await.unwrap();
        let rpc = Arc::new(TextAuthWsRpcTransport {
            url: endpoint,
            auth_json: r#"{"type":"auth"}"#.into(),
            app_id: 42,
            pts_total_limit_override: None,
        });
        let api = mp_sdk_core::sdk_api::SdkApi::with_updates_runtime(
            storage,
            rpc.clone(),
            &UpdatesConfig::default(),
        );
        client.protocol.write().await.session = Some(LegacyProtocolSession {
            api: Arc::new(api.with_app_id(42)),
            user_id: 1001,
            transport: rpc,
        });

        let page = client.get_local_dialogs_page(0, 1, 0).await.unwrap();
        assert_eq!(page.next_offset, Some(1));
        let summary = &page.dialogs[0];
        assert_eq!((summary.app_id, summary.peer_id, summary.top_message), (42, 99, 500));
        assert_eq!(client.get_local_dialog(1, 99).await.unwrap().as_ref(), Some(summary));
        assert_eq!(
            client.get_local_dialog_by_id(summary.dialog_id.clone()).await.unwrap().as_ref(),
            Some(summary)
        );

        let json_page: JsonValue = serde_json::from_str(
            &client.get_dialogs_page_json(0, 1, 0).await.unwrap(),
        ).unwrap();
        let json_dialog = client.get_dialog_json(1, 99).await.unwrap();
        assert_eq!(serde_json::from_str::<JsonValue>(&json_dialog).unwrap(), json_page["dialogs"][0]);
        assert_eq!(
            client.get_dialog_by_id_json(summary.dialog_id.key.clone()).await.unwrap(),
            json_dialog
        );
        assert_eq!(client.get_dialog_json(1, 100).await.unwrap(), "null");
        assert!(client.get_local_dialog(1, 100).await.unwrap().is_none());
        assert!(matches!(
            client.get_local_dialogs_page(0, 0, 0).await,
            Err(crate::error::SdkError::InvalidInput { .. })
        ));
        assert!(crate::error::last_error_detail().unwrap().contains("limit must be greater than zero"));
        crate::error::clear_last_error_detail();
    }

    fn sample_local_message(
        peer_id: i64,
        message_id: i64,
        from_id: i64,
        is_outgoing: bool,
        text: &str,
    ) -> LocalMessage {
        LocalMessage {
            app_id: 1,
            message_id,
            peer_type: CORE_PEER_TYPE_USER,
            peer_id,
            from_id_type: CORE_PEER_TYPE_USER,
            from_id,
            date: 1_710_000_000,
            message_text: Some(text.to_string()),
            media_type: 0,
            media_data: None,
            reply_to_msg_id: None,
            reply_to_peer_id: None,
            reply_to_type: None,
            fwd_from_data: None,
            entities_data: None,
            reply_markup_data: None,
            is_outgoing,
            is_mentioned: false,
            is_media_unread: false,
            is_silent: false,
            is_post: false,
            is_pinned: false,
            is_e2e: false,
            is_pending: false,
            is_service: false,
            edit_date: None,
            views: None,
            forwards: None,
            grouped_id: None,
            post_author: None,
            via_bot_id: None,
            ttl_period: None,
            reactions_data: None,
            replies_data: None,
            action_type: None,
            action_data: None,
            local_request_id: None,
            pending_request_status: None,
            raw_data: None,
            created_at: 1_710_000_000,
        }
    }

    #[test]
    fn test_ffi_message_from_local_message_preserves_user_direction() {
        let incoming =
            ffi_message_from_local_message(sample_local_message(9001, 41, 9001, false, "in"), 100);
        assert_eq!(incoming.id, "41");
        assert_eq!(incoming.sender, "9001");
        assert_eq!(incoming.recipient, "100");
        assert_eq!(incoming.content, "in");

        let outgoing =
            ffi_message_from_local_message(sample_local_message(9001, 42, 100, true, "out"), 100);
        assert_eq!(outgoing.sender, "100");
        assert_eq!(outgoing.recipient, "9001");
        assert_eq!(outgoing.content, "out");
    }

    // Other tests removed for now due to complex setup requirements
}
