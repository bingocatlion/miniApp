type ProtocolSdkApi = Arc<Mutex<Option<Rc<SdkApi>>>>;

/// Invokes the device key on the JavaScript thread that supplied the callback.
#[cfg(target_arch = "wasm32")]
struct BrowserImDeviceSigner(send_wrapper::SendWrapper<js_sys::Function>);

#[cfg(target_arch = "wasm32")]
#[async_trait(?Send)]
impl mp_sdk_core::im::credentials::ImDeviceSigner for BrowserImDeviceSigner {
    /// Accepts an immediate or asynchronous Ed25519 signature from the host.
    async fn sign(&self, input: &[u8]) -> mp_sdk_core::errors::Result<[u8; 64]> {
        use crate::device_signer::{sign_device, SignatureError};
        use mp_sdk_core::errors::SdkError;

        sign_device(&self.0, input)
            .await
            .map_err(|error| match error {
                SignatureError::Rejected => {
                    SdkError::Network("platform IM device signing failed".into())
                }
                SignatureError::Malformed => SdkError::Auth(
                    "platform IM device signer must return a 64-byte Uint8Array".into(),
                ),
            })
    }
}

/// Lets the browser PUT to its configured object-storage origin without passing session keys.
#[cfg(target_arch = "wasm32")]
async fn put_attachment_in_browser(
    put: &js_sys::Function,
    grant: im_protocol::protocol::FilePresignedUploadResponse,
) -> mp_sdk_core::errors::Result<Option<String>> {
    let data = serde_json::json!({
        "fileId": grant.file_id,
        "url": grant.upload_url,
        "method": grant.method,
        "expiresAt": grant.expires_at,
        "headers": grant.required_headers,
    });
    invoke_attachment_put(put, &data).await
}

/// Calls the configured storage callback with the grant and reads its bounded receipt.
#[cfg(target_arch = "wasm32")]
async fn invoke_attachment_put(
    put: &js_sys::Function,
    grant: &impl Serialize,
) -> mp_sdk_core::errors::Result<Option<String>> {
    use mp_sdk_core::errors::SdkError;
    let transfer_failure = || SdkError::Network("browser attachment PUT failed".into());
    let data = grant
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|_| SdkError::Serialization("invalid browser attachment grant".into()))?;
    let result = put
        .call1(&JsValue::UNDEFINED, &data)
        .map_err(|_| transfer_failure())?;
    let receipt = wasm_bindgen_futures::JsFuture::from(Promise::resolve(&result))
        .await
        .map_err(|_| transfer_failure())?;
    if receipt.is_null() {
        return Ok(None);
    }
    receipt
        .as_string()
        .filter(|etag| !etag.is_empty() && etag.len() <= 256)
        .map(Some)
        .ok_or_else(|| SdkError::Serialization("invalid browser PUT receipt".into()))
}

#[cfg(target_arch = "wasm32")]
struct BrowserMultipartOptions {
    put: js_sys::Function,
    on_checkpoint: js_sys::Function,
    resume: Option<mp_sdk_core::file_protocol_client::AttachmentMultipartCheckpoint>,
}

#[cfg(target_arch = "wasm32")]
impl BrowserMultipartOptions {
    /// Keeps callbacks local and decodes only the limited retry checkpoint as structured data.
    fn from_js(options: JsValue) -> Result<Self, JsValue> {
        use wasm_bindgen::JsCast;
        let invalid = || to_js_sdk_error("InvalidInput", "invalid multipart attachment options");
        let callback = |key: &str| {
            js_sys::Reflect::get(&options, &JsValue::from_str(key))
                .and_then(|value| value.dyn_into::<js_sys::Function>())
                .map_err(|_| invalid())
        };
        let value =
            js_sys::Reflect::get(&options, &JsValue::from_str("resume")).map_err(|_| invalid())?;
        let resume = if value.is_null() || value.is_undefined() {
            None
        } else {
            Some(serde_wasm_bindgen::from_value(value).map_err(|_| invalid())?)
        };
        Ok(Self {
            put: callback("put")?,
            on_checkpoint: callback("onCheckpoint")?,
            resume,
        })
    }
}

/// Opens a short-lived file bearer using the proven identity of this messaging instance.
#[cfg(target_arch = "wasm32")]
async fn open_browser_attachment_connection(
    instance: &Mutex<Option<ProtocolRuntimeState>>,
    auth_origin: &str,
    wire_app_ref: &str,
    device_session: &str,
    noise_private_key: &[u8],
    sign_device_proof: js_sys::Function,
) -> Result<mp_sdk_core::im::adapter::FileProtocolRuntime, JsValue> {
    use crate::error::sdk_error_to_js_value;
    use mp_sdk_core::im::credentials::ImCredentialProvider;
    let noise = <[u8; 32]>::try_from(noise_private_key)
        .map_err(|_| to_js_sdk_error("InvalidInput", "Noise private key must be 32 bytes"))?;
    let normal = instance
        .lock()
        .await
        .as_ref()
        .map(|state| state.runtime.clone())
        .ok_or_else(|| to_js_sdk_error("InvalidIdentity", "platform IM session is unavailable"))?;
    let provider = ImCredentialProvider::new(auth_origin).map_err(sdk_error_to_js_value)?;
    let signer = BrowserImDeviceSigner(send_wrapper::SendWrapper::new(sign_device_proof));
    provider
        .connect_file(wire_app_ref, device_session, &noise, &signer, &normal)
        .await
        .map_err(sdk_error_to_js_value)
}

/// Stops receiving file ranges as soon as the browser abandons the attachment.
#[cfg(target_arch = "wasm32")]
async fn download_attachment_until_abort(
    client: &mp_sdk_core::file_protocol_client::FileProtocolClient,
    file_id: &str,
    size: i64,
    mime: &str,
    range: Option<std::ops::RangeInclusive<i64>>,
    signal: &web_sys::AbortSignal,
) -> Result<Vec<u8>, JsValue> {
    use crate::error::sdk_error_to_js_value;
    use futures::future::{select, Either};
    use mp_sdk_core::errors::SdkError;
    use wasm_bindgen::{closure::Closure, JsCast};

    let cancelled = || sdk_error_to_js_value(SdkError::operation_cancelled());
    if signal.aborted() {
        return Err(cancelled());
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let mut send = Some(send);
    let listener = Closure::<dyn FnMut()>::new(move || {
        if let Some(send) = send.take() {
            let _ = send.send(());
        }
    });
    signal.add_event_listener_with_callback("abort", listener.as_ref().unchecked_ref())?;
    let download = std::pin::pin!(async {
        match range {
            Some(range) => {
                client
                    .download_attachment_range(file_id, size, mime, range)
                    .await
            }
            None => client.download_attachment(file_id, size, mime).await,
        }
    });
    let result = match select(download, receive).await {
        Either::Left((result, _)) if !signal.aborted() => result.map_err(sdk_error_to_js_value),
        _ => Err(cancelled()),
    };
    let _ = signal.remove_event_listener_with_callback("abort", listener.as_ref().unchecked_ref());
    result
}

/// Uses the same authenticated file connection and cancellation for full and partial reads.
#[cfg(target_arch = "wasm32")]
#[allow(clippy::too_many_arguments)]
fn browser_attachment_download(
    instance: Arc<Mutex<Option<ProtocolRuntimeState>>>,
    auth_origin: String,
    wire_app_ref: String,
    device_session: String,
    noise_private_key: Vec<u8>,
    sign_device_proof: js_sys::Function,
    file_id: String,
    size_bytes: String,
    mime_type: String,
    requested: Option<(String, String)>,
    signal: web_sys::AbortSignal,
) -> Promise {
    use crate::error::sdk_error_to_js_value;
    use mp_sdk_core::{errors::SdkError, file_protocol_client::FileProtocolClient};

    wasm_bindgen_futures::future_to_promise(async move {
        if signal.aborted() {
            return Err(sdk_error_to_js_value(SdkError::operation_cancelled()));
        }
        let size = size_bytes.parse::<i64>().map_err(|_| {
            to_js_sdk_error("InvalidInput", "invalid message attachment byte count")
        })?;
        let range = if let Some((start, end)) = requested {
            let invalid = || to_js_sdk_error("InvalidInput", "invalid message attachment interval");
            let start = start.parse::<i64>().map_err(|_| invalid())?;
            let end = end.parse::<i64>().map_err(|_| invalid())?;
            if start < 0 || end < start || end >= size {
                return Err(invalid());
            }
            Some(start..=end)
        } else {
            None
        };
        let file = open_browser_attachment_connection(
            &instance,
            &auth_origin,
            &wire_app_ref,
            &device_session,
            &noise_private_key,
            sign_device_proof,
        )
        .await?;
        let client = FileProtocolClient::from_file_runtime(&file);
        let read =
            download_attachment_until_abort(&client, &file_id, size, &mime_type, range, &signal)
                .await;
        let _ = file.disconnect().await;
        if signal.aborted() {
            return Err(sdk_error_to_js_value(SdkError::operation_cancelled()));
        }
        read.map(|bytes| js_sys::Uint8Array::from(bytes.as_slice()).into())
    })
}

/// Requested encryption mode for the browser IM runtime.
#[wasm_bindgen]
#[derive(Clone, Copy)]
pub enum ImEncryption {
    Plain,
    E2ee,
}

impl From<ImEncryption> for mp_sdk_core::im::ImEncryption {
    /// Uses core IM policy for the exported Web enum.
    fn from(encryption: ImEncryption) -> Self {
        match encryption {
            ImEncryption::Plain => Self::Plain,
            ImEncryption::E2ee => Self::E2ee,
        }
    }
}

/// Notification token providers supported by the authenticated IM host.
#[wasm_bindgen]
#[derive(Clone, Copy)]
pub enum ImPushTokenProvider {
    Apns,
    ApnsSandbox,
    Fcm,
    Harmony,
}

impl From<ImPushTokenProvider> for mp_sdk_core::PushTokenProvider {
    /// Passes Web host notification channels through the same core mapping as native hosts.
    fn from(provider: ImPushTokenProvider) -> Self {
        match provider {
            ImPushTokenProvider::Apns => Self::Apns,
            ImPushTokenProvider::ApnsSandbox => Self::ApnsSandbox,
            ImPushTokenProvider::Fcm => Self::Fcm,
            ImPushTokenProvider::Harmony => Self::Harmony,
        }
    }
}

/// Promise result for the public offline outbox APIs.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen(typescript_custom_section)]
const OUTBOX_TYPES: &str = include_str!("../../types/wire2-outbox.d.ts");

/// Parses the caller's explicit stable message ID.
#[cfg(target_arch = "wasm32")]
fn parse_outbox_id(value: &str) -> Result<Uuid, JsValue> {
    Uuid::parse_str(value)
        .map_err(|_| to_js_sdk_error("InvalidInput", "client message ID must be a UUIDv7"))
}

/// Projects a stored send receipt without rounding full-width Wire2 positions.
#[cfg(target_arch = "wasm32")]
pub(crate) fn encode_outbox_status(
    status: Option<mp_sdk_core::im::outbox::AppOutboxStatus>,
) -> Result<JsValue, JsValue> {
    use mp_sdk_core::im::outbox::AppOutboxStatus;

    let value = match status {
        None => return Ok(JsValue::NULL),
        Some(AppOutboxStatus::Queued) => serde_json::json!({"state":"queued"}),
        Some(AppOutboxStatus::Rejected { code }) => {
            serde_json::json!({"state":"rejected", "code":code})
        }
        Some(AppOutboxStatus::Sent(receipt)) => {
            let key = receipt.key.ok_or_else(|| {
                to_js_sdk_error("StorageUnavailable", "stored send receipt is incomplete")
            })?;
            serde_json::json!({
                "state":"sent",
                "convSeq":key.conv_seq.to_string(),
                "randomId":key.random_id.to_string(),
                "pts":receipt.pts.to_string(),
            })
        }
    };
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(map_core_error)
}

/// Requires a runtime previously authenticated for this client instance.
#[cfg(target_arch = "wasm32")]
fn wire2_outbox_not_ready() -> JsValue {
    to_js_sdk_error(
        "NotReady",
        "configure an authenticated Wire2 v2 runtime first",
    )
}

/// Preserves input, rejection and storage categories across the browser boundary.
#[cfg(target_arch = "wasm32")]
fn map_outbox_error(error: mp_sdk_core::SdkError) -> JsValue {
    let kind = match error {
        mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::InvalidInput(_), .. } => "InvalidInput",
        mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 409, .. }, .. } => "Conflict",
        _ => "StorageUnavailable",
    };
    to_js_sdk_error(kind, error.to_string())
}

/// Captures the negotiated link and verifies that it belongs to the instance's account.
async fn basic_group_link(
    instance: &Arc<Mutex<Option<ProtocolRuntimeState>>>,
) -> Result<
    (
        ProtocolClientRpcTransport,
        im_protocol::wire2::SessionHandle,
    ),
    JsValue,
> {
    let unavailable = || to_js_sdk_error("NotReady", "the authenticated group link changed");
    let guard = instance.lock().await;
    let state = guard.as_ref().ok_or_else(unavailable)?;
    let transport = ProtocolClientRpcTransport::from_runtime(&state.runtime);
    let identity = transport.envelope_sync_scope().ok_or_else(unavailable)?;
    if identity.app_id != state.app_id || identity.account_user_id() != Some(state.protocol_user_id)
    {
        return Err(unavailable());
    }
    let link = transport.wire2_sync_session().ok_or_else(unavailable)?;
    Ok((transport, link))
}

/// Rejects a result from a retired connection even when a replacement uses the same account.
async fn require_basic_group_link(
    instance: &Arc<Mutex<Option<ProtocolRuntimeState>>>,
    original: &im_protocol::wire2::SessionHandle,
) -> Result<(), JsValue> {
    let (_, active) = basic_group_link(instance).await?;
    if Arc::ptr_eq(&active.session, &original.session) {
        Ok(())
    } else {
        Err(to_js_sdk_error(
            "NotReady",
            "the authenticated group link changed",
        ))
    }
}

/// Reads a fresh group through the same instance link before and after the operation.
async fn current_basic_group_view(
    instance: &Arc<Mutex<Option<ProtocolRuntimeState>>>,
    group_id: &str,
) -> Result<mp_sdk_core::im::group_view::CurrentGroupView, JsValue> {
    let group_id = envelope_history::position(group_id)?;
    let (transport, original) = basic_group_link(instance).await?;
    let result = mp_sdk_core::im::group_view::fetch_current_group(&transport, group_id).await;
    require_basic_group_link(instance, &original).await?;
    result.map_err(|error| match error {
        mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } => envelope_history::group_unavailable(),
        other => map_core_error(other),
    })
}

/// Messaging Client for WASM
#[wasm_bindgen]
pub struct MessagingClient {
    api_endpoint: String,
    connection_state: ConnectionState,
    message_callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
    connection_callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
    update_callback: Arc<std::sync::Mutex<Option<js_sys::Function>>>,
    update_listener: Arc<SharedWasmUpdateListener>,
    get_difference_pts_total_limit_override: Arc<std::sync::Mutex<Option<i32>>>,
    protocol_runtime: Arc<Mutex<Option<ProtocolRuntimeState>>>,
    protocol_sdk_api: ProtocolSdkApi,
    #[cfg(target_arch = "wasm32")]
    wire2_outbox: Arc<Mutex<Option<Arc<mp_sdk_core::im::outbox::BrowserImOutbox>>>>,
}

#[wasm_bindgen]
impl MessagingClient {
    /// Preserves the original constructor for applications using the compatibility build.
    #[cfg(feature = "legacy-client")]
    #[wasm_bindgen(constructor)]
    pub fn new(api_endpoint: String, _auth_manager: &AuthManager) -> Self {
        Self::for_wire2(api_endpoint)
    }

    /// Creates a standalone browser IM client for subsequent Wire2 authentication.
    #[wasm_bindgen(js_name = forWire2)]
    pub fn for_wire2(api_endpoint: String) -> Self {
        let update_callback = Arc::new(std::sync::Mutex::new(None));
        Self {
            api_endpoint,
            connection_state: ConnectionState::Disconnected,
            message_callback: Arc::new(std::sync::Mutex::new(None)),
            connection_callback: Arc::new(std::sync::Mutex::new(None)),
            update_listener: Arc::new(SharedWasmUpdateListener::new(update_callback.clone())),
            update_callback,
            get_difference_pts_total_limit_override: Arc::new(std::sync::Mutex::new(None)),
            protocol_runtime: Arc::new(Mutex::new(None)),
            protocol_sdk_api: Arc::new(Mutex::new(None)),
            #[cfg(target_arch = "wasm32")]
            wire2_outbox: Arc::new(Mutex::new(None)),
        }
    }

    /// Configure protocol runtime for authenticated requests.
    #[wasm_bindgen]
    pub fn configure_protocol_runtime(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
    ) -> Promise {
        self.configure_protocol_runtime_internal(user_id, access_token, server_url, None)
    }

    /// Configure protocol runtime for authenticated requests with an explicit backend app_id.
    #[wasm_bindgen]
    pub fn configure_protocol_runtime_with_app_id(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        app_id: i64,
    ) -> Promise {
        self.configure_protocol_runtime_internal(user_id, access_token, server_url, Some(app_id))
    }

    /// Configure the authenticated browser IM runtime with an explicit encryption mode.
    #[wasm_bindgen(js_name = configureProtocolRuntimeWithEncryption)]
    pub fn configure_protocol_runtime_with_encryption(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        encryption: ImEncryption,
        app_id: Option<i64>,
    ) -> Promise {
        if let Err(error) = mp_sdk_core::im::ImEncryption::from(encryption).check_supported() {
            return Promise::reject(&crate::error::sdk_error_to_js_value(error));
        }
        self.configure_protocol_runtime_internal(user_id, access_token, server_url, app_id)
    }

    /// Opens an IM channel from the platform device session and the host's signing callback.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = configureProtocolRuntimeFromPlatform, unchecked_return_type = "Promise<void>")]
    pub fn configure_protocol_runtime_from_platform(
        &self,
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        app_access_token: Option<String>,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
        encryption: ImEncryption,
    ) -> Promise {
        use crate::error::sdk_error_to_js_value;
        use mp_sdk_core::im::credentials::ImCredentialProvider;

        if let Err(error) = mp_sdk_core::im::ImEncryption::from(encryption).check_supported() {
            return Promise::reject(&sdk_error_to_js_value(error));
        }
        let Ok(noise_private_key) = <[u8; 32]>::try_from(noise_private_key.as_slice()) else {
            return Promise::reject(&to_js_sdk_error(
                "InvalidInput",
                "Noise private key must be 32 bytes",
            ));
        };
        let client = self.duplicate();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _configure_guard = configure_lock.lock().await;
            let provider =
                ImCredentialProvider::new(&auth_origin).map_err(sdk_error_to_js_value)?;
            let (runtime, _renewals) = provider
                .connect(
                    &wire_app_ref,
                    device_session,
                    app_access_token,
                    noise_private_key,
                    BrowserImDeviceSigner(send_wrapper::SendWrapper::new(sign_device_proof)),
                )
                .await
                .map_err(sdk_error_to_js_value)?;
            let prepared = async {
                let scope = ProtocolClientRpcTransport::from_runtime(&runtime)
                    .envelope_sync_scope()
                    .ok_or_else(|| {
                        to_js_sdk_error(
                            "InvalidIdentity",
                            "platform IM session has no confirmed identity",
                        )
                    })?;
                let protocol_user_id = scope.account_user_id().ok_or_else(|| {
                    to_js_sdk_error("InvalidIdentity", "platform IM account identity is invalid")
                })?;
                let server_url = runtime.server_url().await;
                Ok::<_, JsValue>(ProtocolRuntimeState {
                    runtime: runtime.clone(),
                    app_id: scope.app_id,
                    protocol_user_id,
                    server_url,
                    envelope_v2_offered: true,
                })
            }
            .await;
            let state = match prepared {
                Ok(state) => state,
                Err(error) => {
                    client.close_unpublished_runtime(&runtime).await;
                    return Err(error);
                }
            };

            Self::detach_instance_runtime(&client.protocol_runtime, &client.protocol_sdk_api).await;
            client.wire2_outbox.lock().await.take();
            client.install_protocol_runtime(state, true).await?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Reads a received attachment on a dedicated connection for this platform device.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = downloadWire2Attachment, unchecked_return_type = "Promise<Uint8Array>")]
    #[allow(clippy::too_many_arguments)]
    pub fn download_wire2_attachment(
        &self,
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
        file_id: String,
        size_bytes: String,
        mime_type: String,
        signal: web_sys::AbortSignal,
    ) -> Promise {
        browser_attachment_download(
            self.protocol_runtime.clone(),
            auth_origin,
            wire_app_ref,
            device_session,
            noise_private_key,
            sign_device_proof,
            file_id,
            size_bytes,
            mime_type,
            None,
            signal,
        )
    }

    /// Reads one inclusive attachment byte interval through the proven browser device.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = downloadWire2AttachmentRange, unchecked_return_type = "Promise<Uint8Array>")]
    #[allow(clippy::too_many_arguments)]
    pub fn download_wire2_attachment_range(
        &self,
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
        file_id: String,
        size_bytes: String,
        mime_type: String,
        start_byte: String,
        end_byte: String,
        signal: web_sys::AbortSignal,
    ) -> Promise {
        browser_attachment_download(
            self.protocol_runtime.clone(),
            auth_origin,
            wire_app_ref,
            device_session,
            noise_private_key,
            sign_device_proof,
            file_id,
            size_bytes,
            mime_type,
            Some((start_byte, end_byte)),
            signal,
        )
    }

    /// Uploads and confirms a private file without submitting a message.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = uploadWire2Attachment, unchecked_return_type = "Promise<Wire2UploadedAttachment>")]
    #[allow(clippy::too_many_arguments)]
    pub fn upload_wire2_attachment(
        &self,
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
        conversation: String,
        client_message_id: String,
        file_name: String,
        bytes: Vec<u8>,
        signal: web_sys::AbortSignal,
        #[wasm_bindgen(unchecked_param_type = "(uploadedBytes: number) => void")]
        on_progress: js_sys::Function,
        #[wasm_bindgen(
            unchecked_param_type = "((grant: Wire2AttachmentPutGrant) => Promise<string | null>) | null"
        )]
        put: Option<js_sys::Function>,
        #[wasm_bindgen(unchecked_param_type = "Wire2AttachmentMultipartOptions | null")]
        multipart: Option<JsValue>,
    ) -> Promise {
        use crate::error::sdk_error_to_js_value;
        use im_protocol::protocol::{FileUploadRequest, MediaType};
        use mp_sdk_core::{errors::SdkError, file_protocol_client::FileProtocolClient};

        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            if signal.aborted() {
                return Err(sdk_error_to_js_value(SdkError::operation_cancelled()));
            }
            let multipart = multipart
                .map(BrowserMultipartOptions::from_js)
                .transpose()?;
            let id = parse_outbox_id(&client_message_id)?;
            if id.get_version_num() != 7 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "client message ID must be a UUIDv7",
                ));
            }
            let intent = FileUploadRequest {
                bucket: "private".into(),
                filename: file_name,
                data: bytes,
                client_file_id: id.to_string(),
                conversation: Some(envelope_history::plain_conversation(&conversation)?),
                ..Default::default()
            };
            let file = open_browser_attachment_connection(
                &instance,
                &auth_origin,
                &wire_app_ref,
                &device_session,
                &noise_private_key,
                sign_device_proof,
            )
            .await?;
            let file_client = FileProtocolClient::from_file_runtime(&file);
            let cancelled = || signal.aborted();
            let progress = |uploaded| {
                let _ = on_progress.call1(&JsValue::UNDEFINED, &JsValue::from_f64(uploaded as f64));
            };
            let result = if let Some(BrowserMultipartOptions {
                put,
                on_checkpoint,
                resume,
            }) = multipart
            {
                file_client
                    .upload_message_attachment_direct_multipart(
                        intent,
                        resume,
                        |grant| {
                            let put = put.clone();
                            async move {
                                invoke_attachment_put(&put, &grant).await?.ok_or_else(|| {
                                    SdkError::Serialization(
                                        "browser multipart PUT returned no ETag".into(),
                                    )
                                })
                            }
                        },
                        cancelled,
                        progress,
                        |checkpoint| {
                            if let Ok(value) = checkpoint
                                .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
                            {
                                let _ = on_checkpoint.call1(&JsValue::UNDEFINED, &value);
                            }
                        },
                    )
                    .await
            } else if let Some(put) = &put {
                file_client
                    .upload_message_attachment_direct(
                        intent,
                        |grant| put_attachment_in_browser(put, grant),
                        cancelled,
                        progress,
                    )
                    .await
            } else {
                file_client
                    .upload_message_attachment(intent, cancelled, progress)
                    .await
            };
            let _ = file.disconnect().await;
            let (file_id, kind) = result.map_err(sdk_error_to_js_value)?;
            if signal.aborted() {
                return Err(sdk_error_to_js_value(SdkError::operation_cancelled()));
            }
            let kind = match kind {
                MediaType::Photo => "photo",
                MediaType::Video => "video",
                MediaType::Audio => "audio",
                _ => "file",
            };
            serde_json::json!({ "fileId": file_id, "kind": kind })
                .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
                .map_err(|_| to_js_sdk_error("SerializationError", "invalid attachment receipt"))
        })
    }

    /// Releases an unfinished direct multipart upload after the user discards its draft.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = abortWire2MultipartAttachment, unchecked_return_type = "Promise<void>")]
    #[allow(clippy::too_many_arguments)]
    pub fn abort_wire2_multipart_attachment(
        &self,
        auth_origin: String,
        wire_app_ref: String,
        device_session: String,
        noise_private_key: Vec<u8>,
        #[wasm_bindgen(
            unchecked_param_type = "(input: Uint8Array) => Uint8Array | Promise<Uint8Array>"
        )]
        sign_device_proof: js_sys::Function,
        file_id: String,
        upload_id: String,
    ) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let file = open_browser_attachment_connection(
                &instance,
                &auth_origin,
                &wire_app_ref,
                &device_session,
                &noise_private_key,
                sign_device_proof,
            )
            .await?;
            let client =
                mp_sdk_core::file_protocol_client::FileProtocolClient::from_file_runtime(&file);
            let result = client
                .abort_direct_attachment_multipart(&file_id, &upload_id)
                .await;
            let _ = file.disconnect().await;
            result.map_err(crate::error::sdk_error_to_js_value)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Returns the identity confirmed for this client instance, or null before connection.
    #[wasm_bindgen(js_name = getConfirmedImScope)]
    pub fn get_confirmed_im_scope(&self) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let guard = instance.lock().await;
            let Some(state) = guard.as_ref() else {
                return Ok(JsValue::NULL);
            };
            let Some(scope) =
                ProtocolClientRpcTransport::from_runtime(&state.runtime).envelope_sync_scope()
            else {
                return Ok(JsValue::NULL);
            };
            let user = scope
                .account_user_id()
                .filter(|user| *user == state.protocol_user_id)
                .filter(|_| scope.app_id == state.app_id)
                .ok_or_else(|| {
                    to_js_sdk_error(
                        "InvalidIdentity",
                        "confirmed IM scope does not match this runtime",
                    )
                })?;
            serde_json::json!({
                "appId": scope.app_id.to_string(),
                "userId": user.to_string(),
                "deviceRef": scope.device_ref,
            })
            .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
            .map_err(|_| {
                to_js_sdk_error(
                    "SerializationError",
                    "could not serialize confirmed IM scope",
                )
            })
        })
    }

    /// Reads a fresh basic-group identity through this client's own authenticated Wire2 link.
    #[wasm_bindgen(js_name = getCurrentBasicGroup, unchecked_return_type = "Promise<Wire2BasicGroupIdentity>")]
    pub fn get_current_basic_group(&self, group_id: String) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let view = current_basic_group_view(&instance, &group_id).await?;
            to_js_json_value(&serde_json::json!({
                "appId": view.app_id.to_string(),
                "callerId": view.caller_id.to_string(),
                "groupId": view.conversation.id.to_string(),
                "title": view.title,
            }))
            .map_err(map_core_error)
        })
    }

    /// Reads the authorized roster, caller role and member revision using lossless decimal IDs.
    #[wasm_bindgen(js_name = getWire2BasicGroupRoster, unchecked_return_type = "Promise<Wire2BasicGroupRoster>")]
    pub fn get_wire2_basic_group_roster(&self, group_id: String) -> Promise {
        use mp_sdk_core::im::group_view::GroupMemberRole;
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let view = current_basic_group_view(&instance, &group_id).await?;
            let role = |value| match value {
                GroupMemberRole::Creator => "creator",
                GroupMemberRole::Admin => "admin",
                GroupMemberRole::Member => "member",
            };
            let owner = view.self_role == GroupMemberRole::Creator;
            let rights = view.admin_rights.as_ref();
            let members = view
                .members
                .iter()
                .map(|member| {
                    serde_json::json!({
                        "userId": member.user_id.to_string(), "role": role(member.role),
                    })
                })
                .collect::<Vec<_>>();
            to_js_json_value(&serde_json::json!({
                "appId": view.app_id.to_string(), "callerId": view.caller_id.to_string(),
                "groupId": view.conversation.id.to_string(), "title": view.title, "about": view.about,
                "infoRevision": view.revision.to_string(),
                "memberRevision": view.member_revision.to_string(), "selfRole": role(view.self_role),
                "canEditInfo": owner || rights.is_some_and(|mask| mask.change_info == Some(true)),
                "canInvite": owner || rights.is_some_and(|mask| mask.invite_users == Some(true)),
                "canRemove": owner || rights.is_some_and(|mask| mask.ban_users == Some(true)),
                "members": members,
            })).map_err(map_core_error)
        })
    }

    /// Edits one field of a current basic group using the instance's original authorized link.
    #[wasm_bindgen(js_name = editWire2BasicGroupInfo, unchecked_return_type = "Promise<void>")]
    pub fn edit_wire2_basic_group_info(
        &self,
        group_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2GroupInfoField")] field: String,
        value: String,
    ) -> Promise {
        use mp_sdk_core::im::group_operations::{edit_basic_group_info, GroupInfoEdit};
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let group_id = envelope_history::position(&group_id)?;
            let edit = match field.as_str() {
                "title" => GroupInfoEdit::Title(&value),
                "about" => GroupInfoEdit::About(&value),
                _ => {
                    return Err(to_js_sdk_error(
                        "InvalidInput",
                        "invalid group metadata field",
                    ))
                }
            };
            let (transport, original) = basic_group_link(&instance).await?;
            let result = edit_basic_group_info(&transport, group_id, edit).await;
            require_basic_group_link(&instance, &original).await?;
            result.map_err(|error| match error {
                mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } => {
                    envelope_history::group_unavailable()
                }
                other => map_core_error(other),
            })?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Submits a stable group operation and returns its receipt only on the original link.
    #[wasm_bindgen(js_name = createWire2BasicGroup, unchecked_return_type = "Promise<Wire2GroupCreationResult>")]
    pub fn create_wire2_basic_group(
        &self,
        operation_id: String,
        title: String,
        #[wasm_bindgen(unchecked_param_type = "string[]")] member_ids: JsValue,
    ) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let invalid = || {
                to_js_sdk_error(
                    "InvalidInput",
                    "invalid stable group operation or member list",
                )
            };
            let operation = uuid::Uuid::parse_str(&operation_id)
                .ok()
                .filter(|id| !id.is_nil() && id.to_string() == operation_id)
                .ok_or_else(invalid)?;
            if !js_sys::Array::is_array(&member_ids)
                || !(1..=199).contains(&member_ids.unchecked_ref::<js_sys::Array>().length())
            {
                return Err(invalid());
            }
            let ids: Vec<String> =
                serde_wasm_bindgen::from_value(member_ids).map_err(|_| invalid())?;
            let members = ids
                .iter()
                .map(|id| envelope_history::position(id))
                .collect::<Result<Vec<_>, _>>()?;
            let retired = || to_js_sdk_error("NotReady", "the authenticated group link changed");
            let transport = {
                let guard = instance.lock().await;
                let state = guard.as_ref().ok_or_else(retired)?;
                let transport = ProtocolClientRpcTransport::from_runtime(&state.runtime);
                let identity = transport.envelope_sync_scope().ok_or_else(retired)?;
                if identity.app_id != state.app_id
                    || identity.account_user_id() != Some(state.protocol_user_id)
                {
                    return Err(retired());
                }
                transport
            };
            let original = transport.wire2_sync_session().ok_or_else(retired)?;
            let result = mp_sdk_core::im::group_operations::create_basic_group(
                &transport, operation, &title, &members,
            )
            .await;
            let guard = instance.lock().await;
            let state = guard.as_ref().ok_or_else(retired)?;
            let current = ProtocolClientRpcTransport::from_runtime(&state.runtime)
                .wire2_sync_session()
                .ok_or_else(retired)?;
            if !Arc::ptr_eq(&current.session, &original.session) {
                return Err(retired());
            }
            let value = match result {
                Ok(reference) => {
                    serde_json::json!({ "state": "created", "groupId": reference.id.to_string() })
                }
                Err(mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: code @ (400 | 403 | 404 | 409 | 413 | 422 | 501), .. }, .. }) => {
                    serde_json::json!({ "state": "rejected", "code": code })
                }
                Err(error) => return Err(map_core_error(error)),
            };
            to_js_json_value(&value).map_err(map_core_error)
        })
    }

    /// Submits a stable member operation and checks the exact group receipt on the same link.
    #[wasm_bindgen(js_name = changeWire2BasicGroupMembership, unchecked_return_type = "Promise<Wire2GroupMembershipResult>")]
    pub fn change_wire2_basic_group_membership(
        &self,
        operation_id: String,
        group_id: String,
        user_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2GroupMembershipAction")] action: String,
    ) -> Promise {
        use mp_sdk_core::im::group_operations::{GroupInvitationStatus, GroupMembershipChange};
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let invalid = || to_js_sdk_error("InvalidInput", "invalid stable membership operation");
            let operation = uuid::Uuid::parse_str(&operation_id)
                .ok()
                .filter(|id| !id.is_nil() && id.to_string() == operation_id)
                .ok_or_else(invalid)?;
            let change = match action.as_str() {
                "invite" => GroupMembershipChange::Invite,
                "remove" => GroupMembershipChange::Remove,
                "promote" => GroupMembershipChange::SetAdmin(true),
                "demote" => GroupMembershipChange::SetAdmin(false),
                _ => return Err(invalid()),
            };
            let group = envelope_history::position(&group_id)?;
            let member = envelope_history::position(&user_id)?;
            let (transport, original) = basic_group_link(&instance).await?;
            let outcome = mp_sdk_core::im::group_operations::change_basic_group_membership(
                &transport, operation, group, member, change,
            )
            .await;
            require_basic_group_link(&instance, &original).await?;
            let result = match outcome {
                Ok(GroupInvitationStatus::Completed {
                    conversation,
                    changed,
                    member_revision,
                }) => serde_json::json!({
                    "state": "completed", "groupId": conversation.id.to_string(),
                    "changed": changed, "memberRevision": member_revision.to_string(),
                }),
                Err(mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: code @ (400 | 403 | 404 | 409 | 413 | 422 | 501), .. }, .. }) => serde_json::json!({ "state": "rejected", "code": code }),
                Err(error) => return Err(map_core_error(error)),
                Ok(_) => {
                    return Err(to_js_sdk_error(
                        "SerializationError",
                        "invalid group membership receipt",
                    ))
                }
            };
            to_js_json_value(&result).map_err(map_core_error)
        })
    }

    /// Searches public users using only this client's authenticated IM runtime.
    #[wasm_bindgen(js_name = searchImUsers, unchecked_return_type = "Promise<ImPublicUser[]>")]
    pub fn search_im_users(&self, query: String, limit: i32) -> Promise {
        search_im_users_promise(self.protocol_runtime.clone(), query, limit)
    }

    /// Reads a public user profile with its full-width protocol identity.
    #[wasm_bindgen(js_name = getImUserProfile, unchecked_return_type = "Promise<ImPublicUser>")]
    pub fn get_im_user_profile(&self, user_id: String) -> Promise {
        get_im_user_profile_promise(self.protocol_runtime.clone(), user_id)
    }

    /// Reads a TURN-only grant for the current instance without persisting credentials.
    #[cfg(feature = "p2p")]
    #[wasm_bindgen(js_name = getWire2TurnGrant, unchecked_return_type = "Promise<ImTurnGrant>")]
    pub fn get_wire2_turn_grant(&self) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let state = confirmed_user_runtime(&instance).await?;
            let grant = AccountSession::from_runtime(state.protocol_user_id, &state.runtime)
                .get_wire2_turn_grant()
                .await
                .map_err(map_core_error)?;
            let current = confirmed_user_runtime(&instance).await?;
            if !Arc::ptr_eq(&state.runtime.client(), &current.runtime.client()) {
                return Err(to_js_sdk_error(
                    "InvalidIdentity",
                    "IM connection changed during TURN request",
                ));
            }
            serde_wasm_bindgen::to_value(&grant)
                .map_err(|_| to_js_sdk_error("SerializationError", "could not encode TURN grant"))
        })
    }

    /// Sends transient input state for a private or basic-group conversation on this verified link.
    #[wasm_bindgen(js_name = setWire2Typing, unchecked_return_type = "Promise<void>")]
    pub fn set_wire2_typing(&self, conversation: String, active: bool) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            use im_protocol::protocol::{
                send_message_action::Kind, MessagesSetTypingRequest, SendMessageAction,
                SendMessageCancelActionCtor, SendMessageTypingActionCtor,
            };

            let session = confirmed_user_session(instance).await?;
            let group = conversation.starts_with("chat:");
            let target = if group {
                let parsed = envelope_history::plain_conversation(&conversation)?;
                input_peer::Kind::InputPeerChat(im_protocol::protocol::InputPeerChatCtor {
                    chat_id: parsed.id,
                    app_id: None,
                })
            } else {
                let user = session.user_id();
                let peer = envelope_history::private_counterparty(&conversation, user)?;
                if peer == user {
                    return Ok(JsValue::UNDEFINED);
                }
                input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id: peer,
                    access_hash: 0,
                    app_id: None,
                })
            };
            let action = if active {
                Kind::SendMessageTypingAction(SendMessageTypingActionCtor {})
            } else {
                Kind::SendMessageCancelAction(SendMessageCancelActionCtor {})
            };
            tracing::debug!(active, group, "sending transient conversation typing state");
            let receipt = session
                .messages_set_typing(MessagesSetTypingRequest {
                    peer: Some(InputPeer { kind: Some(target) }),
                    top_msg_id: None,
                    action: Some(SendMessageAction { kind: Some(action) }),
                })
                .await
                .map_err(|error| match error {
                    mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } if group => {
                        envelope_history::group_unavailable()
                    }
                    other => map_core_error(other),
                })?;
            if !receipt.result {
                return Err(to_js_sdk_error(
                    "ApiError",
                    "typing update was not accepted",
                ));
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Sets a private or basic-group pin through this instance's confirmed runtime.
    #[wasm_bindgen(js_name = setWire2DialogPinned, unchecked_return_type = "Promise<void>")]
    pub fn set_wire2_dialog_pinned(&self, conversation: String, pinned: bool) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let session = confirmed_user_session(instance).await?;
            let accepted = if conversation.starts_with("chat:") {
                let group = envelope_history::plain_conversation(&conversation)?;
                session
                    .set_basic_group_dialog_pin(group.id, pinned)
                    .await
                    .map_err(|error| match error {
                        mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } => {
                            envelope_history::group_unavailable()
                        }
                        other => map_core_error(other),
                    })?
            } else {
                let peer =
                    envelope_history::private_counterparty(&conversation, session.user_id())?;
                session
                    .set_private_dialog_pin(peer, pinned)
                    .await
                    .map_err(map_core_error)?
            };
            if !accepted {
                return Err(to_js_sdk_error("ApiError", "dialog pin was not accepted"));
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Changes a manual unread mark in this instance's authenticated PLAIN conversation.
    #[wasm_bindgen(js_name = setWire2DialogUnread, unchecked_return_type = "Promise<void>")]
    pub fn set_wire2_dialog_unread(&self, conversation: String, unread: bool) -> Promise {
        use im_protocol::protocol::{input_peer, InputPeer, InputPeerChatCtor, InputPeerUserCtor};

        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let session = confirmed_user_session(instance).await?;
            let group = conversation.starts_with("chat:");
            let kind = if group {
                let target = envelope_history::plain_conversation(&conversation)?;
                input_peer::Kind::InputPeerChat(InputPeerChatCtor {
                    chat_id: target.id,
                    app_id: None,
                })
            } else {
                let peer =
                    envelope_history::private_counterparty(&conversation, session.user_id())?;
                input_peer::Kind::InputPeerUser(InputPeerUserCtor {
                    user_id: peer,
                    access_hash: 0,
                    app_id: None,
                })
            };
            let accepted = session
                .messages_mark_dialog_unread_for_peer(InputPeer { kind: Some(kind) }, unread)
                .await
                .map_err(|error| match error {
                    mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } if group => {
                        envelope_history::group_unavailable()
                    }
                    other => map_core_error(other),
                })?;
            if !accepted {
                return Err(to_js_sdk_error(
                    "ApiError",
                    "dialog unread mark was not accepted",
                ));
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Searches visible PLAIN messages through this client's confirmed Wire2 connection.
    #[wasm_bindgen(js_name = searchWire2Messages, unchecked_return_type = "Promise<Wire2MessageSearchPage>")]
    pub fn search_wire2_messages(
        &self,
        conversation: String,
        query: String,
        before: Option<String>,
        limit: i32,
    ) -> Promise {
        let instance = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let session = confirmed_user_session(instance).await?;
            let target = envelope_history::plain_conversation(&conversation)?;
            let group = conversation.starts_with("chat:");
            if !group {
                envelope_history::private_counterparty(&conversation, session.user_id())?;
            }
            let before = before
                .as_deref()
                .map(envelope_history::position)
                .transpose()?
                .unwrap_or(0);
            let page = session
                .search_wire2_messages(target.clone(), query, before, limit)
                .await
                .map_err(|error| match error {
                    mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } if group => {
                        envelope_history::group_unavailable()
                    }
                    other => envelope_history::history_error(other),
                })?;
            envelope_history::search_response(&conversation, &target, page)
        })
    }

    /// Registers or replaces the host's push token using this client's Wire2 identity.
    #[wasm_bindgen(js_name = registerPushToken, unchecked_return_type = "Promise<void>")]
    pub fn register_push_token(&self, provider: ImPushTokenProvider, token: String) -> Promise {
        let instance_api = self.protocol_sdk_api.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _configure_guard = configure_lock.lock().await;
            let api = instance_api.lock().await.clone().ok_or_else(|| {
                to_js_sdk_error(
                    "NotReady",
                    "configure the authenticated Wire2 runtime first",
                )
            })?;
            api.register_host_push_token(provider.into(), token)
                .await
                .map_err(map_core_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Detaches the current account's device relations and revokes its authorization.
    #[wasm_bindgen(js_name = onHostLogout)]
    pub async fn on_host_logout(&mut self) -> Result<(), JsValue> {
        let configure_lock = protocol_runtime_configure_lock();
        let _configure_guard = configure_lock.lock().await;
        let api = self.protocol_sdk_api.lock().await.clone();
        if let Some(api) = api {
            api.logout_host_account().await.map_err(map_core_error)?;
        }
        Self::detach_instance_runtime(&self.protocol_runtime, &self.protocol_sdk_api).await;
        #[cfg(target_arch = "wasm32")]
        self.wire2_outbox.lock().await.take();
        self.update_connection_state(ConnectionState::Disconnected);
        Ok(())
    }

    fn configure_protocol_runtime_internal(
        &self,
        user_id: String,
        access_token: String,
        server_url: Option<String>,
        app_id: Option<i64>,
    ) -> Promise {
        let api_endpoint = self.api_endpoint.clone();
        let client = self.duplicate();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _configure_guard = configure_lock.lock().await;
            if access_token.trim().is_empty() {
                return Err(to_js_sdk_error("InvalidInput", "access_token is required"));
            }

            let preauthenticated = parse_preauthenticated_protocol_session(access_token.as_str())?;
            let protocol_user_id = preauthenticated
                .as_ref()
                .and_then(|(_, session)| session.protocol_user_id)
                .map_or_else(|| resolve_protocol_user_id(&user_id), Ok)?;
            let envelope_v2_offered = preauthenticated
                .as_ref()
                .is_some_and(|(_, session)| session.wire2_message_envelope_v2);
            let app_id = app_id
                .or_else(|| {
                    preauthenticated
                        .as_ref()
                        .and_then(|(_, session)| session.app_id)
                })
                .unwrap_or(protocol_user_id);
            if app_id <= 0 {
                return Err(to_js_sdk_error("InvalidInput", "app_id must be positive"));
            }
            let api_id = i32::try_from(app_id).map_err(|_| {
                to_js_sdk_error("InvalidInput", "app_id must fit into protocol int32 api_id")
            })?;
            let resolved_url =
                resolve_protocol_ws_url(server_url.as_deref().unwrap_or(&api_endpoint))?;
            log_messaging_step(&format!(
                "configure_protocol_runtime: start app_id={} user_id={} server_url={}",
                app_id, protocol_user_id, resolved_url
            ));

            {
                let guard = client.protocol_runtime.lock().await;
                if guard.as_ref().is_some_and(|state| {
                    state.app_id == app_id
                        && state.protocol_user_id == protocol_user_id
                        && state.server_url == resolved_url
                        && state.envelope_v2_offered == envelope_v2_offered
                }) {
                    log_messaging_step(
                        "configure_protocol_runtime: reuse existing instance runtime",
                    );
                    return Ok(JsValue::UNDEFINED);
                }
            }

            *client.protocol_sdk_api.lock().await = None;
            #[cfg(target_arch = "wasm32")]
            client.wire2_outbox.lock().await.take();
            if let Some(state) = client.protocol_runtime.lock().await.take() {
                log_messaging_step(
                    "configure_protocol_runtime: disconnect previous instance runtime",
                );
                let _ = state.runtime.disconnect().await;
            }
            let transport_config = TransportConfig {
                server_url: resolved_url.clone(),
                ..TransportConfig::default()
            };
            log_messaging_step("configure_protocol_runtime: connecting protocol runtime");
            let mut client_config = im_protocol::client::ClientConfig::default();
            client_config.device_model = "Mp Web SDK".to_string();
            // wire2 (ADR-0019): server key (signed key-set + pinned root, or pinned key), device Noise key and the
            // access token come from the AUTH_JSON configuration; the token travels in msg3, never in text frames
            if let Some((auth_json, session)) = preauthenticated.as_ref() {
                let now_us = (js_sys::Date::now() * 1_000.0) as i64;
                client_config.wire = Some(session.wire2_config(auth_json, now_us)?);
            }
            let runtime =
                ProtocolClientRuntime::connect_with_client_config(transport_config, client_config)
                    .await
                    .map_err(map_core_error)?;
            runtime.set_app_id(app_id).map_err(map_core_error)?;
            log_messaging_step("configure_protocol_runtime: runtime connected");

            if let Some((_, session)) = preauthenticated.as_ref() {
                // msg3 credential → SESSION(AUTHENTICATED) is awaited by start(); then bind the Uk ids
                runtime.client().start().await.map_err(map_core_error)?;
                runtime
                    .restore_pre_authenticated_session(session.device_id, session.session_id)
                    .await
                    .map_err(map_core_error)?;
                log_messaging_step(
                    "configure_protocol_runtime: pre-authenticated session restored",
                );
            } else {
                runtime.client().start().await.map_err(map_core_error)?;
                let session = AccountSession::from_runtime(protocol_user_id, &runtime);
                session
                    .auth_import_web_token_authorization(AuthImportWebTokenAuthorizationRequest {
                        api_id,
                        api_hash: "web".to_string(),
                        web_auth_token: format!("uid:{}", protocol_user_id),
                    })
                    .await
                    .map_err(map_core_error)?;
                log_messaging_step("configure_protocol_runtime: auth imported");
            }
            runtime.start_receive_loop();

            let envelope_v2_selected = runtime.client().session_handle().is_some_and(|session| {
                session.has_capability(im_protocol::wire2::control::MESSAGE_ENVELOPE_V2)
                    && session.session.lock().is_authenticated()
            });
            if !envelope_v2_selected {
                bootstrap_runtime_updates_state(
                    &runtime,
                    app_id,
                    protocol_user_id,
                    resolved_url.as_str(),
                )
                .await?;
            }
            client
                .install_protocol_runtime(
                    ProtocolRuntimeState {
                        runtime,
                        app_id,
                        protocol_user_id,
                        server_url: resolved_url,
                        envelope_v2_offered,
                    },
                    envelope_v2_selected,
                )
                .await?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Commits PLAIN text to the last verified Wire2 application's browser outbox.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2Text, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_text(
        &self,
        conversation: String,
        client_message_id: String,
        text: String,
    ) -> Promise {
        use im_protocol::protocol::{
            message_content, message_envelope, MessageContent, MessageEnvelope, TextContent,
        };

        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            let id = parse_outbox_id(&client_message_id)?;
            let conversation = envelope_history::plain_conversation(&conversation)?;
            if text.trim().is_empty() {
                return Err(to_js_sdk_error("InvalidInput", "message text is required"));
            }
            let envelope = MessageEnvelope {
                version: 1,
                conversation: Some(conversation),
                payload: Some(message_envelope::Payload::Plain(MessageContent {
                    kind: Some(message_content::Kind::Text(TextContent {
                        text,
                        ..Default::default()
                    })),
                    ..Default::default()
                })),
                ..Default::default()
            };
            outbox.queue(id, envelope).await.map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Queues a private or basic-group text reply with a lossless decimal target sequence.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2TextReply, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_text_reply(
        &self,
        conversation: String,
        client_message_id: String,
        target_sequence: String,
        text: String,
    ) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            let id = parse_outbox_id(&client_message_id)?;
            outbox
                .queue_text_reply(&conversation, id, &target_sequence, text)
                .await
                .map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Writes a committed text edit to the verified account's durable outbox.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2TextEdit, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_text_edit(
        &self,
        conversation: String,
        client_message_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2TextEditTarget")] target: JsValue,
        text: String,
    ) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let conversation = envelope_history::plain_conversation(&conversation)?;
            let target = envelope_history::committed_message_target(target)?;
            let id = parse_outbox_id(&client_message_id)?;
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            outbox
                .queue_text_edit(conversation, id, target, text)
                .await
                .map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Persists a reference-only withdrawal in the verified account's durable outbox.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2Retract, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_retract(
        &self,
        conversation: String,
        client_message_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2MessageTarget")] target: JsValue,
    ) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let conversation = envelope_history::plain_conversation(&conversation)?;
            let target = envelope_history::committed_message_target(target)?;
            let id = parse_outbox_id(&client_message_id)?;
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            outbox
                .queue_retraction(conversation, id, target)
                .await
                .map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Persists an explicit reaction change for an exact visible PLAIN message.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2Reaction, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_reaction(
        &self,
        conversation: String,
        client_message_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2MessageTarget")] target: JsValue,
        emoji: String,
        remove: bool,
    ) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let conversation = envelope_history::plain_conversation(&conversation)?;
            let target = envelope_history::committed_message_target(target)?;
            let id = parse_outbox_id(&client_message_id)?;
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            outbox
                .queue_reaction(conversation, id, target, emoji, remove)
                .await
                .map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Queues a reference-only PLAIN forward without accepting client-supplied source content.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2Forward, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_forward(
        &self,
        conversation: String,
        client_message_id: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2ForwardRequest")] request: JsValue,
    ) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            let id = parse_outbox_id(&client_message_id)?;
            let envelope = envelope_history::forward_request(&conversation, request)?;
            outbox.queue(id, envelope).await.map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Persists a confirmed file reference in the same durable outbox as messages.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = queueWire2Attachment, unchecked_return_type = "Promise<void>")]
    pub fn queue_wire2_attachment(
        &self,
        conversation: String,
        client_message_id: String,
        file_id: String,
        kind: String,
        caption: String,
    ) -> Promise {
        use im_protocol::protocol::MediaType;
        use mp_sdk_core::im::outbox::plain_attachment_envelope;
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let id = parse_outbox_id(&client_message_id)?;
            let conversation = envelope_history::plain_conversation(&conversation)?;
            let file_id = Uuid::parse_str(&file_id)
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(|| to_js_sdk_error("InvalidInput", "attachment file ID is invalid"))?;
            let media_type = match kind.as_str() {
                "photo" => MediaType::Photo,
                "video" => MediaType::Video,
                "audio" => MediaType::Audio,
                "file" => MediaType::File,
                _ => {
                    return Err(to_js_sdk_error(
                        "InvalidInput",
                        "attachment category is invalid",
                    ))
                }
            };
            let envelope = plain_attachment_envelope(conversation, file_id, media_type, caption)
                .map_err(crate::error::sdk_error_to_js_value)?;
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            outbox.queue(id, envelope).await.map_err(map_outbox_error)?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Reads the persisted browser delivery state without rounding Wire2 positions.
    #[cfg(target_arch = "wasm32")]
    #[wasm_bindgen(js_name = getWire2OutboxStatus, unchecked_return_type = "Promise<Wire2OutboxStatus | null>")]
    pub fn get_wire2_outbox_status(&self, client_message_id: String) -> Promise {
        let outbox = self.wire2_outbox.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _guard = configure_lock.lock().await;
            let outbox = outbox
                .lock()
                .await
                .clone()
                .ok_or_else(wire2_outbox_not_ready)?;
            let id = parse_outbox_id(&client_message_id)?;
            encode_outbox_status(outbox.status(id).await.map_err(map_outbox_error)?)
        })
    }

    /// Upload local identity key material (`e2ee.uploadIdentityKey`).
    #[wasm_bindgen]
    pub fn e2ee_upload_identity_key(
        &self,
        ed25519_public_key: Vec<u8>,
        x25519_public_key: Vec<u8>,
        registration_id: u32,
        force_replace: bool,
    ) -> Promise {
        e2ee_upload_identity_key_promise(
            ed25519_public_key,
            x25519_public_key,
            registration_id,
            force_replace,
        )
    }

    /// Check whether identity key exists on server (`e2ee.checkIdentityKey`).
    #[wasm_bindgen]
    pub fn e2ee_check_identity_key(&self) -> Promise {
        e2ee_check_identity_key_promise()
    }

    /// Upload one signed prekey for one device (`e2ee.uploadSignedPreKey`).
    #[wasm_bindgen]
    pub fn e2ee_upload_signed_prekey(
        &self,
        device_id: String,
        key_id: u32,
        public_key: Vec<u8>,
        signature: Vec<u8>,
        timestamp: i64,
    ) -> Promise {
        e2ee_upload_signed_prekey_promise(device_id, key_id, public_key, signature, timestamp)
    }

    /// Upload one-time prekeys for one device (`e2ee.uploadOneTimePreKeys`).
    ///
    /// `one_time_prekeys` should be an array of `{ key_id: number, public_key: Uint8Array | number[] }`.
    #[wasm_bindgen]
    pub fn e2ee_upload_one_time_prekeys(
        &self,
        device_id: String,
        one_time_prekeys: JsValue,
    ) -> Promise {
        e2ee_upload_one_time_prekeys_promise(device_id, one_time_prekeys)
    }

    /// Query one peer's key bundle list (`e2ee.getKeyBundle`).
    #[wasm_bindgen]
    pub fn e2ee_get_key_bundle(&self, user_id: i64, device_id: Option<String>) -> Promise {
        e2ee_get_key_bundle_promise(user_id, device_id)
    }

    /// Query server one-time prekey count for one device (`e2ee.getPreKeyCount`).
    #[wasm_bindgen]
    pub fn e2ee_get_prekey_count(&self, device_id: String) -> Promise {
        e2ee_get_prekey_count_promise(device_id)
    }

    /// Query user device list and prekey status (`e2ee.getDevices`).
    #[wasm_bindgen]
    pub fn e2ee_get_devices(&self, user_id: Option<i64>) -> Promise {
        e2ee_get_devices_promise(user_id)
    }

    /// Raw protobuf account call: `account.setAuthorizationTTL`.
    #[wasm_bindgen]
    pub fn account_set_authorization_ttl_raw(&self, request_bytes: Vec<u8>) -> Promise {
        account_set_authorization_ttl_raw_promise(request_bytes)
    }

    /// Raw protobuf protocol call: `initConnection`.
    #[wasm_bindgen]
    pub fn init_connection_raw(&self, request_bytes: Vec<u8>) -> Promise {
        init_connection_raw_promise(request_bytes)
    }

    /// Raw protobuf protocol call: `messages.getDhConfig`.
    #[wasm_bindgen]
    pub fn messages_get_dh_config_raw(&self, request_bytes: Vec<u8>) -> Promise {
        messages_get_dh_config_raw_promise(request_bytes)
    }

    /// Initialize local private E2EE runtime for private chat encryption/decryption.
    #[wasm_bindgen]
    pub fn e2ee_init_private_runtime(
        &self,
        user_id: i64,
        device_id: String,
        store_backend: E2eePrivateStoreBackendType,
        store_path: Option<String>,
        storage_key_hex: Option<String>,
    ) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            if user_id <= 0 {
                return Err(to_js_sdk_error("InvalidInput", "user_id must be positive"));
            }
            let normalized_device_id = device_id.trim().to_string();
            if normalized_device_id.is_empty() {
                return Err(to_js_sdk_error("InvalidInput", "device_id is required"));
            }

            let (backend_name, machine) = match store_backend {
                E2eePrivateStoreBackendType::Memory => {
                    let machine = WasmCryptoMachine::create(user_id, normalized_device_id.clone())
                        .await
                        .map_err(|error| {
                            to_js_sdk_error(
                                "CryptographicError",
                                format!(
                                    "e2ee_init_private_runtime(memory) failed: {}",
                                    extract_js_error_message(&error)
                                ),
                            )
                        })?;
                    ("memory".to_string(), machine)
                }
                E2eePrivateStoreBackendType::IndexedDb => {
                    let db_name = store_path
                        .as_ref()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| {
                            format!(
                                "mp_e2ee_indexeddb_{}_{}",
                                user_id,
                                normalized_device_id.replace('-', "_")
                            )
                        });
                    let key_hex = storage_key_hex
                        .as_ref()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            to_js_sdk_error(
                                "InvalidInput",
                                "storage_key_hex is required for indexeddb backend",
                            )
                        })?;
                    let storage_key = parse_storage_key_hex(key_hex.as_str())?;
                    let machine = WasmCryptoMachine::create_with_indexeddb_store(
                        user_id,
                        normalized_device_id.clone(),
                        db_name,
                        storage_key.as_slice(),
                    )
                    .await
                    .map_err(|error| {
                        to_js_sdk_error(
                            "CryptographicError",
                            format!(
                                "e2ee_init_private_runtime(indexeddb) failed: {}",
                                extract_js_error_message(&error)
                            ),
                        )
                    })?;
                    ("indexeddb".to_string(), machine)
                }
                E2eePrivateStoreBackendType::SqliteWasm => {
                    let db_path = store_path
                        .as_ref()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| {
                            format!(
                                "mp_e2ee_{}_{}.db",
                                user_id,
                                normalized_device_id.replace('-', "_")
                            )
                        });
                    let key_hex = storage_key_hex
                        .as_ref()
                        .map(|value| value.trim().to_string())
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            to_js_sdk_error(
                                "InvalidInput",
                                "storage_key_hex is required for sqlite_wasm backend",
                            )
                        })?;
                    let storage_key = parse_storage_key_hex(key_hex.as_str())?;
                    {
                        let _ = (db_path, storage_key);
                        return Err(to_js_sdk_error(
                            "FeatureNotSupported",
                            "sqlite_wasm backend requires bindings-wasm feature `e2ee-runtime-sqlite-wasm`",
                        ));
                    }
                }
            };

            ensure_private_runtime_enabled(&machine)
                .await
                .map_err(|error| {
                    to_js_sdk_error(
                        "CryptographicError",
                        format!(
                            "e2ee_init_private_runtime enable failed: {}",
                            extract_js_error_message(&error)
                        ),
                    )
                })?;

            private_e2ee_runtime_replace(WasmPrivateE2eeRuntimeState {
                machine: Arc::new(machine),
                device_id: normalized_device_id,
                backend: backend_name,
                attached_to_updates: false,
                encrypted_chat_peers: HashMap::new(),
                explicit_chat_peer_candidates: HashMap::new(),
                probe_attempt_total: 0,
                probe_success_total: 0,
                online_probe_attempt_total: 0,
                online_probe_success_total: 0,
                mapping_unresolved_total: 0,
                mapping_unresolved_no_candidate_total: 0,
                pending_unresolved_messages: HashMap::new(),
            });
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Attach local private E2EE runtime to updates pipeline for auto decrypt.
    #[wasm_bindgen]
    pub fn e2ee_attach_private_runtime_to_updates(&self) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            private_e2ee_runtime_mark_attached()?;
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Set explicit encrypted chat mapping (`chat_id -> peer_user_id`) for auto decrypt.
    #[wasm_bindgen]
    pub fn e2ee_set_chat_peer_mapping(&self, chat_id: i32, peer_user_id: i64) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            set_private_e2ee_chat_peer_mapping(chat_id, peer_user_id)?;

            let persisted_context = {
                let guard = runtime_state.lock().await;
                guard.as_ref().map(|state| {
                    (
                        state.server_url.clone(),
                        state.app_id,
                        state.protocol_user_id,
                    )
                })
            };
            if let Some((server_url, app_id, protocol_user_id)) = persisted_context {
                persist_private_e2ee_peer_mapping(server_url.as_str(), app_id, protocol_user_id);
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Set explicit encrypted chat candidate peers (`chat_id -> peer_user_ids[]`) for auto decrypt.
    #[wasm_bindgen]
    pub fn e2ee_set_chat_peer_candidates(&self, chat_id: i32, peer_user_ids: Vec<i64>) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            set_private_e2ee_chat_peer_candidates(chat_id, peer_user_ids)?;

            let persisted_context = {
                let guard = runtime_state.lock().await;
                guard.as_ref().map(|state| {
                    (
                        state.server_url.clone(),
                        state.app_id,
                        state.protocol_user_id,
                    )
                })
            };
            if let Some((server_url, app_id, protocol_user_id)) = persisted_context {
                persist_private_e2ee_peer_mapping(server_url.as_str(), app_id, protocol_user_id);
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Encrypt private message using local runtime with auto session bootstrap.
    #[wasm_bindgen]
    pub fn e2ee_encrypt_private_with_auto_session(
        &self,
        local_device_id: String,
        peer_user_id: i64,
        peer_device_id: String,
        plaintext: Vec<u8>,
    ) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            if peer_user_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "peer_user_id must be positive",
                ));
            }
            if plaintext.is_empty() {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "plaintext must not be empty",
                ));
            }
            let normalized_local_device_id = local_device_id.trim().to_string();
            if normalized_local_device_id.is_empty() {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "local_device_id is required",
                ));
            }
            let normalized_peer_device_id = peer_device_id.trim().to_string();
            if normalized_peer_device_id.is_empty() {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "peer_device_id is required",
                ));
            }

            let runtime = private_e2ee_runtime_snapshot().ok_or_else(|| {
                to_js_sdk_error("NotReady", "private e2ee runtime not initialized")
            })?;
            if runtime.device_id != normalized_local_device_id {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    format!("local_device_id mismatch: expected {}", runtime.device_id),
                ));
            }
            let machine = runtime.machine.clone();

            ensure_private_runtime_enabled(machine.as_ref())
                .await
                .map_err(|error| {
                    to_js_sdk_error(
                        "CryptographicError",
                        format!(
                            "e2ee_encrypt_private_with_auto_session enable failed: {}",
                            extract_js_error_message(&error)
                        ),
                    )
                })?;

            let ciphertext_result = machine
                .e2ee_encrypt(
                    peer_user_id,
                    normalized_peer_device_id.clone(),
                    plaintext.as_slice(),
                    None,
                )
                .await;

            let ciphertext = match ciphertext_result {
                Ok(value) => value.to_vec(),
                Err(error) if is_missing_peer_bundle_error(&error) => {
                    let bundle_json =
                        fetch_peer_bundle_json(peer_user_id, normalized_peer_device_id.as_str())
                            .await?;
                    let retry = machine
                        .e2ee_encrypt(
                            peer_user_id,
                            normalized_peer_device_id.clone(),
                            plaintext.as_slice(),
                            Some(bundle_json),
                        )
                        .await
                        .map_err(|retry_error| {
                            to_js_sdk_error(
                                "CryptographicError",
                                format!(
                                    "e2ee encrypt retry failed: {}",
                                    extract_js_error_message(&retry_error)
                                ),
                            )
                        })?;
                    retry.to_vec()
                }
                Err(error) => {
                    return Err(to_js_sdk_error(
                        "CryptographicError",
                        format!("e2ee encrypt failed: {}", extract_js_error_message(&error)),
                    ));
                }
            };

            Ok(Uint8Array::from(ciphertext.as_slice()).into())
        })
    }

    /// Decrypt private message using local runtime.
    #[wasm_bindgen]
    pub fn e2ee_decrypt_private(&self, peer_user_id: i64, ciphertext: Vec<u8>) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            if peer_user_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "peer_user_id must be positive",
                ));
            }
            if ciphertext.is_empty() {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "ciphertext must not be empty",
                ));
            }
            let machine = private_e2ee_runtime_snapshot()
                .map(|runtime| runtime.machine)
                .ok_or_else(|| {
                    to_js_sdk_error("NotReady", "private e2ee runtime not initialized")
                })?;

            ensure_private_runtime_enabled(machine.as_ref())
                .await
                .map_err(|error| {
                    to_js_sdk_error(
                        "CryptographicError",
                        format!(
                            "e2ee_decrypt_private enable failed: {}",
                            extract_js_error_message(&error)
                        ),
                    )
                })?;

            let decrypted = machine
                .e2ee_decrypt(peer_user_id, ciphertext.as_slice())
                .await
                .map_err(|error| {
                    to_js_sdk_error(
                        "CryptographicError",
                        format!(
                            "e2ee_decrypt_private failed: {}",
                            extract_js_error_message(&error)
                        ),
                    )
                })?;

            Ok(Uint8Array::from(decrypted.plaintext().to_vec().as_slice()).into())
        })
    }

    /// Return runtime capability snapshot for E2EE.
    #[wasm_bindgen]
    pub fn e2ee_runtime_capabilities(&self) -> JsValue {
        let _ = self;
        let runtime = private_e2ee_runtime_snapshot();
        e2ee_runtime_capabilities_value(runtime.as_ref())
    }

    /// Set message listener callback
    #[wasm_bindgen]
    pub fn set_message_listener(&mut self, callback: Option<js_sys::Function>) {
        replace_shared_callback(&self.message_callback, callback);
    }

    /// Set connection state listener callback
    #[wasm_bindgen]
    pub fn set_connection_state_listener(&mut self, callback: Option<js_sys::Function>) {
        replace_shared_callback(&self.connection_callback, callback);
    }

    /// Set update listener callback
    #[wasm_bindgen]
    pub fn set_update_listener(&mut self, callback: Option<js_sys::Function>) {
        replace_shared_callback(&self.update_callback, callback);
        if let Err(error) = register_protocol_runtime_update_listener(&self.update_listener) {
            log_messaging_warn(&format!(
                "set_update_listener: deferred protocol listener registration: {:?}",
                error
            ));
        }
    }

    /// Override `updates.getDifference.pts_total_limit` for deterministic harness coverage.
    #[wasm_bindgen]
    pub fn set_get_difference_pts_total_limit_for_testing(&mut self, limit: Option<i32>) {
        if let Ok(mut guard) = self.get_difference_pts_total_limit_override.lock() {
            *guard = limit.filter(|value| *value > 0);
        }
    }

    /// Explicitly enable or disable the diagnostic raw `messages.getHistory` helper.
    ///
    /// This is intentionally disabled by default so application history loading
    /// cannot accidentally bypass the scoped, hole-aware `get_message_history`
    /// API. Production chat surfaces should not enable this flag.
    #[wasm_bindgen]
    pub fn set_raw_history_diagnostic_enabled(&mut self, enabled: bool) {
        RAW_HISTORY_DIAGNOSTIC_ENABLED.store(enabled, Ordering::Relaxed);
    }

    /// Return non-secret protocol runtime diagnostics for smoke harnesses.
    #[wasm_bindgen]
    pub fn get_protocol_runtime_debug_snapshot(&self) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            let snapshot = {
                let guard = runtime_state.lock().await;
                guard.as_ref().map(|state| {
                    let update_state = state.runtime.update_state().lock().state();
                    serde_json::json!({
                        "configured": true,
                        "app_id": state.app_id,
                        "protocol_user_id": state.protocol_user_id,
                        "server_url": state.server_url,
                        "device_id": state.runtime.client().get_device_id(),
                        "connection_state": format!("{:?}", state.runtime.client().get_connection_state()),
                        "updates": {
                            "pts": update_state.pts,
                            "qts": update_state.qts,
                            "date": update_state.date,
                            "seq": update_state.seq,
                        }
                    })
                })
            }
            .unwrap_or_else(|| serde_json::json!({ "configured": false }));
            to_js_value(&snapshot).map_err(|error| {
                to_js_sdk_error(
                    "SerializationError",
                    format!(
                        "failed to serialize protocol runtime debug snapshot: {}",
                        error
                    ),
                )
            })
        })
    }

    /// Get pending request list.
    #[wasm_bindgen]
    pub fn get_pending_requests(&self) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let store = pending_requests_state();
            let mut items: Vec<WasmPendingRequest> = store.lock().await.values().cloned().collect();
            items.sort_by_key(|item| item.local_request_id);
            to_js_value(&items).map_err(|error| {
                to_js_sdk_error(
                    "SerializationError",
                    format!("failed to serialize pending request list: {}", error),
                )
            })
        })
    }

    /// Get pending request count.
    #[wasm_bindgen]
    pub fn pending_request_count(&self) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            let store = pending_requests_state();
            let count = store.lock().await.len() as f64;
            Ok(JsValue::from_f64(count))
        })
    }

    /// Retry all failed requests.
    #[wasm_bindgen]
    pub fn retry_all_failed_requests(&self) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            let pending_ids: Vec<i64> = {
                let store = pending_requests_state();
                let guard = store.lock().await;
                guard.keys().copied().collect()
            };
            let mut success_count: u32 = 0;
            for local_request_id in pending_ids {
                let request = {
                    let store = pending_requests_state();
                    let guard = store.lock().await;
                    guard.get(&local_request_id).cloned()
                };
                let Some(request) = request else {
                    continue;
                };
                let runtime_snapshot = {
                    let guard = runtime_state.lock().await;
                    guard
                        .as_ref()
                        .map(|state| (state.runtime.clone(), state.protocol_user_id))
                };
                let Some((runtime, protocol_user_id)) = runtime_snapshot else {
                    update_pending_request_error(
                        local_request_id,
                        "protocol runtime not configured".to_string(),
                    )
                    .await;
                    continue;
                };
                match try_send_direct(
                    &runtime,
                    protocol_user_id,
                    request.recipient_user_id,
                    request.content.clone(),
                )
                .await
                {
                    Ok(_) => {
                        let store = pending_requests_state();
                        store.lock().await.remove(&local_request_id);
                        success_count = success_count.saturating_add(1);
                    }
                    Err(error) => {
                        let error_message = extract_js_error_message(&error);
                        update_pending_request_error(local_request_id, error_message).await;
                    }
                }
            }
            Ok(JsValue::from_f64(success_count as f64))
        })
    }

    /// Retry one failed request.
    #[wasm_bindgen]
    pub fn retry_failed_request(&self, local_request_id: i64) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            if local_request_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "local_request_id must be positive",
                ));
            }
            let request = {
                let store = pending_requests_state();
                let guard = store.lock().await;
                guard.get(&local_request_id).cloned()
            }
            .ok_or_else(|| {
                to_js_sdk_error(
                    "NotFound",
                    format!("pending request {} not found", local_request_id),
                )
            })?;

            let runtime_snapshot = {
                let guard = runtime_state.lock().await;
                guard
                    .as_ref()
                    .map(|state| (state.runtime.clone(), state.protocol_user_id))
            }
            .ok_or_else(|| {
                to_js_sdk_error(
                    "NotReady",
                    "protocol runtime not configured; cannot retry pending request",
                )
            })?;

            match try_send_direct(
                &runtime_snapshot.0,
                runtime_snapshot.1,
                request.recipient_user_id,
                request.content,
            )
            .await
            {
                Ok(_) => {
                    let store = pending_requests_state();
                    store.lock().await.remove(&local_request_id);
                    Ok(JsValue::UNDEFINED)
                }
                Err(error) => {
                    let message = extract_js_error_message(&error);
                    update_pending_request_error(local_request_id, message).await;
                    Err(error)
                }
            }
        })
    }

    /// Cancel one failed request.
    #[wasm_bindgen]
    pub fn cancel_failed_request(&self, local_request_id: i64) -> Promise {
        wasm_bindgen_futures::future_to_promise(async move {
            if local_request_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "local_request_id must be positive",
                ));
            }
            let store = pending_requests_state();
            let removed = store.lock().await.remove(&local_request_id).is_some();
            Ok(JsValue::from_bool(removed))
        })
    }

    /// Send a message
    #[wasm_bindgen]
    pub fn send_message(&self, content: String, recipient: String) -> Promise {
        let instance_runtime_state = self.protocol_runtime.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            log_messaging_step("send_message: start");
            let normalized_content = content.trim().to_string();
            if normalized_content.is_empty() {
                return Err(to_js_sdk_error("InvalidInput", "content cannot be empty"));
            }
            let recipient_user_id = resolve_protocol_user_id(&recipient)?;
            if recipient_user_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "recipient must resolve to a positive user id",
                ));
            }

            let runtime_snapshot = {
                let guard = instance_runtime_state.lock().await;
                guard
                    .as_ref()
                    .map(|state| (state.runtime.clone(), state.protocol_user_id))
            };
            let Some((runtime, protocol_user_id)) = runtime_snapshot else {
                let queued_id = enqueue_failed_send_request(
                    recipient_user_id,
                    normalized_content.clone(),
                    "protocol runtime not configured".to_string(),
                )
                .await;
                return Err(to_js_sdk_error(
                    "NotReady",
                    format!(
                        "protocol runtime not configured; request queued as {}",
                        queued_id
                    ),
                ));
            };
            log_messaging_step(&format!(
                "send_message: runtime ready sender={} recipient={}",
                protocol_user_id, recipient_user_id
            ));

            let maybe_message_id = match try_send_direct(
                &runtime,
                protocol_user_id,
                recipient_user_id,
                normalized_content.clone(),
            )
            .await
            {
                Ok(message_id) => message_id,
                Err(error) => {
                    let error_message = extract_js_error_message(&error);
                    let queued_id = enqueue_failed_send_request(
                        recipient_user_id,
                        normalized_content,
                        error_message,
                    )
                    .await;
                    return Err(to_js_sdk_error(
                        "NetworkError",
                        format!("send failed and queued as {}", queued_id),
                    ));
                }
            };
            log_messaging_step(&format!(
                "send_message: rpc done recipient={} message_id={:?}",
                recipient_user_id, maybe_message_id
            ));

            match maybe_message_id {
                Some(message_id) => Ok(JsValue::from_str(&message_id.to_string())),
                None => Ok(JsValue::UNDEFINED),
            }
        })
    }

    /// Send feed media to a channel.
    ///
    /// This delegates to core `ChannelSession::send_feed_media`.
    /// Compatibility entrypoint. Prefer `send_feed_media_to_peer` for new integrations.
    #[wasm_bindgen]
    pub fn send_feed_media(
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
    ) -> Promise {
        FEED_COMPAT_SEND_MEDIA_CALLS.fetch_add(1, Ordering::Relaxed);
        send_feed_media_promise(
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
    }

    /// Send feed media using unified peer reference.
    #[wasm_bindgen]
    pub fn send_feed_media_to_peer(
        &self,
        peer: PeerId,
        feed_id: String,
        content_kind: i32,
        title: Option<String>,
        summary: Option<String>,
        caption: Option<String>,
        payload: Option<Vec<u8>>,
        source_channel_id: Option<i64>,
        source_message_id: Option<i64>,
    ) -> Promise {
        match require_channel_peer(&peer, "peer") {
            Ok((channel_id, channel_access_hash)) => send_feed_media_promise(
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
            ),
            Err(error) => js_sys::Promise::reject(&error),
        }
    }

    /// Forward messages from one channel to another channel via core session.
    /// Compatibility entrypoint. Prefer `forward_messages_between_peers` for new integrations.
    #[wasm_bindgen]
    pub fn forward_messages_from_channel(
        &self,
        from_channel_id: i64,
        from_access_hash: i64,
        to_channel_id: i64,
        to_access_hash: i64,
        message_ids: Vec<i64>,
    ) -> Promise {
        FEED_COMPAT_FORWARD_CALLS.fetch_add(1, Ordering::Relaxed);
        forward_messages_promise(
            from_channel_id,
            from_access_hash,
            to_channel_id,
            to_access_hash,
            message_ids,
        )
    }

    /// Forward messages using unified peer references.
    #[wasm_bindgen]
    pub fn forward_messages_between_peers(
        &self,
        from_peer: PeerId,
        to_peer: PeerId,
        message_ids: Vec<i64>,
    ) -> Promise {
        let (from_channel_id, from_access_hash) =
            match require_channel_peer(&from_peer, "from_peer") {
                Ok(values) => values,
                Err(error) => return js_sys::Promise::reject(&error),
            };
        let (to_channel_id, to_access_hash) = match require_channel_peer(&to_peer, "to_peer") {
            Ok(values) => values,
            Err(error) => return js_sys::Promise::reject(&error),
        };
        forward_messages_promise(
            from_channel_id,
            from_access_hash,
            to_channel_id,
            to_access_hash,
            message_ids,
        )
    }

    /// Send protocol-style message to chat/channel peer.
    #[wasm_bindgen]
    pub fn send_message_to_peer(&self, peer: PeerId, content: String) -> Promise {
        send_message_to_peer_promise(peer, content)
    }

    /// Edit message in chat/channel peer.
    #[wasm_bindgen]
    pub fn edit_peer_message(&self, peer: PeerId, message_id: i64, new_content: String) -> Promise {
        edit_peer_message_promise(peer, message_id, new_content)
    }

    /// Delete messages in chat/channel peer.
    #[wasm_bindgen]
    pub fn delete_peer_messages(
        &self,
        peer: PeerId,
        message_ids: Vec<i64>,
        revoke: bool,
    ) -> Promise {
        delete_peer_messages_promise(peer, message_ids, revoke)
    }

    /// Mark chat/channel history as read up to `max_id`.
    #[wasm_bindgen]
    pub fn read_peer_history(&self, peer: PeerId, max_id: i64) -> Promise {
        read_peer_history_promise(peer, max_id)
    }

    /// Mark chat/channel message contents as read.
    #[wasm_bindgen]
    pub fn read_peer_message_contents(&self, peer: PeerId, message_ids: Vec<i64>) -> Promise {
        read_peer_message_contents_promise(peer, message_ids)
    }

    /// Acknowledge received notifications in chat/channel.
    #[wasm_bindgen]
    pub fn received_peer_messages(&self, peer: PeerId, max_id: i64) -> Promise {
        received_peer_messages_promise(peer, max_id)
    }

    /// Set typing state in chat/channel peer.
    #[wasm_bindgen]
    pub fn set_peer_typing(&self, peer: PeerId, is_typing: bool) -> Promise {
        set_peer_typing_promise(peer, is_typing)
    }

    /// Query message view counts in chat/channel peer (`messages.getMessagesViews`).
    #[wasm_bindgen]
    pub fn get_peer_message_views(
        &self,
        peer: PeerId,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> Promise {
        get_peer_message_views_promise(peer, message_ids, increment)
    }

    /// Query message view summary in chat/channel peer (`messages.getMessagesViews`).
    #[wasm_bindgen]
    pub fn get_peer_message_views_summary(
        &self,
        peer: PeerId,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> Promise {
        get_peer_message_views_summary_promise(peer, message_ids, increment)
    }

    /// Query reply count for one message in chat/channel peer (`messages.getReplies`).
    #[wasm_bindgen]
    pub fn get_peer_replies_count(
        &self,
        peer: PeerId,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Promise {
        get_peer_replies_count_promise(peer, msg_id, limit, offset_id)
    }

    /// Query reply summary for one message in chat/channel peer (`messages.getReplies`).
    #[wasm_bindgen]
    pub fn get_peer_replies_summary(
        &self,
        peer: PeerId,
        msg_id: i64,
        limit: i32,
        offset_id: i32,
    ) -> Promise {
        get_peer_replies_summary_promise(peer, msg_id, limit, offset_id)
    }

    /// Query discussion unread count for one message (`messages.getDiscussionMessage`).
    #[wasm_bindgen]
    pub fn get_peer_discussion_unread_count(&self, peer: PeerId, msg_id: i64) -> Promise {
        get_peer_discussion_unread_count_promise(peer, msg_id)
    }

    /// Query discussion summary for one message (`messages.getDiscussionMessage`).
    #[wasm_bindgen]
    pub fn get_peer_discussion_summary(&self, peer: PeerId, msg_id: i64) -> Promise {
        get_peer_discussion_summary_promise(peer, msg_id)
    }

    /// Query unread mentions count in chat/channel peer (`messages.getUnreadMentions`).
    #[wasm_bindgen]
    pub fn get_peer_unread_mentions_count(
        &self,
        peer: PeerId,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Promise {
        get_peer_unread_mentions_count_promise(peer, limit, offset_id, top_msg_id)
    }

    /// Query unread mentions summary in chat/channel peer (`messages.getUnreadMentions`).
    #[wasm_bindgen]
    pub fn get_peer_unread_mentions_summary(
        &self,
        peer: PeerId,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Promise {
        get_peer_unread_mentions_summary_promise(peer, limit, offset_id, top_msg_id)
    }

    /// Mark mentions as read in chat/channel peer (`messages.readMentions`).
    #[wasm_bindgen]
    pub fn read_peer_mentions(&self, peer: PeerId, top_msg_id: Option<i32>) -> Promise {
        read_peer_mentions_promise(peer, top_msg_id)
    }

    /// Query recent locations count in chat/channel peer (`messages.getRecentLocations`).
    #[wasm_bindgen]
    pub fn get_peer_recent_locations_count(&self, peer: PeerId, limit: i32, hash: i64) -> Promise {
        get_peer_recent_locations_count_promise(peer, limit, hash)
    }

    /// Query recent locations summary in chat/channel peer (`messages.getRecentLocations`).
    #[wasm_bindgen]
    pub fn get_peer_recent_locations_summary(
        &self,
        peer: PeerId,
        limit: i32,
        hash: i64,
    ) -> Promise {
        get_peer_recent_locations_summary_promise(peer, limit, hash)
    }

    /// Query peer settings related entity count (`messages.getPeerSettings`).
    #[wasm_bindgen]
    pub fn get_peer_settings_related_count(&self, peer: PeerId) -> Promise {
        get_peer_settings_related_count_promise(peer)
    }

    /// Query peer settings summary (`messages.getPeerSettings`).
    #[wasm_bindgen]
    pub fn get_peer_settings_summary(&self, peer: PeerId) -> Promise {
        get_peer_settings_summary_promise(peer)
    }

    /// Query peer dialogs count (`messages.getPeerDialogs`).
    #[wasm_bindgen]
    pub fn get_peer_dialogs_count(&self, peer: PeerId) -> Promise {
        get_peer_dialogs_count_promise(peer)
    }

    /// Query peer dialogs summary (`messages.getPeerDialogs`).
    #[wasm_bindgen]
    pub fn get_peer_dialogs_summary(&self, peer: PeerId) -> Promise {
        get_peer_dialogs_summary_promise(peer)
    }

    /// Query dialog filters count (`messages.getDialogFilters`).
    #[wasm_bindgen]
    pub fn get_dialog_filters_count(&self) -> Promise {
        get_dialog_filters_count_promise()
    }

    /// Query suggested dialog filters count (`messages.getSuggestedDialogFilters`).
    #[wasm_bindgen]
    pub fn get_suggested_dialog_filters_count(&self) -> Promise {
        get_suggested_dialog_filters_count_promise()
    }

    /// Query dialog filters summary (`messages.getDialogFilters`).
    #[wasm_bindgen]
    pub fn get_dialog_filters_summary(&self) -> Promise {
        get_dialog_filters_summary_promise()
    }

    /// Query suggested dialog filters summary (`messages.getSuggestedDialogFilters`).
    #[wasm_bindgen]
    pub fn get_suggested_dialog_filters_summary(&self) -> Promise {
        get_suggested_dialog_filters_summary_promise()
    }

    /// Remove one dialog filter by id (`messages.updateDialogFilter` with empty filter).
    #[wasm_bindgen]
    pub fn remove_dialog_filter(&self, id: i32) -> Promise {
        remove_dialog_filter_promise(id)
    }

    /// Update dialog filters order (`messages.updateDialogFiltersOrder`).
    #[wasm_bindgen]
    pub fn update_dialog_filters_order(&self, order: Vec<i32>) -> Promise {
        update_dialog_filters_order_promise(order)
    }

    /// Toggle dialog filter tags (`messages.toggleDialogFilterTags`).
    #[wasm_bindgen]
    pub fn toggle_dialog_filter_tags(&self, enabled: bool) -> Promise {
        toggle_dialog_filter_tags_promise(enabled)
    }

    /// Create/update one basic dialog filter (`messages.updateDialogFilter`).
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_dialog_filter_basic(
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
    ) -> Promise {
        upsert_dialog_filter_basic_promise(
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
    }

    /// Create/update one dialog filter with peer lists (`messages.updateDialogFilter`).
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_dialog_filter_with_peers(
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
        pinned_peers: Vec<PeerId>,
        include_peers: Vec<PeerId>,
        exclude_peers: Vec<PeerId>,
    ) -> Promise {
        upsert_dialog_filter_with_peers_promise(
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
    }

    /// Create/update one chatlist-kind dialog filter (`messages.updateDialogFilter`).
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn upsert_dialog_filter_chatlist(
        &self,
        id: i32,
        title: String,
        emoticon: Option<String>,
        title_noanimate: bool,
        color: Option<i32>,
        has_my_invites: bool,
        pinned_peers: Vec<PeerId>,
        include_peers: Vec<PeerId>,
    ) -> Promise {
        upsert_dialog_filter_chatlist_promise(
            id,
            title,
            emoticon,
            title_noanimate,
            color,
            has_my_invites,
            pinned_peers,
            include_peers,
        )
    }

    /// Query dialog unread marks count in chat/channel peer (`messages.getDialogUnreadMarks`).
    #[wasm_bindgen]
    pub fn get_peer_dialog_unread_marks_count(&self, peer: PeerId) -> Promise {
        get_peer_dialog_unread_marks_count_promise(peer)
    }

    /// Query dialog unread marks count (`messages.getDialogUnreadMarks`).
    #[wasm_bindgen]
    pub fn get_dialog_unread_marks_count(&self) -> Promise {
        get_dialog_unread_marks_count_promise()
    }

    /// Query dialog unread marks summary (`messages.getDialogUnreadMarks`).
    #[wasm_bindgen]
    pub fn get_dialog_unread_marks_summary(&self) -> Promise {
        get_dialog_unread_marks_summary_promise()
    }

    /// Query dialog unread marks summary in chat/channel peer (`messages.getDialogUnreadMarks`).
    #[wasm_bindgen]
    pub fn get_peer_dialog_unread_marks_summary(&self, peer: PeerId) -> Promise {
        get_peer_dialog_unread_marks_summary_promise(peer)
    }

    /// Mark/unmark dialog unread in chat/channel peer (`messages.markDialogUnread`).
    #[wasm_bindgen]
    pub fn mark_peer_dialog_unread(&self, peer: PeerId, unread: bool) -> Promise {
        mark_peer_dialog_unread_promise(peer, unread)
    }

    /// Raw query helper for `messages.getDialogs`.
    #[wasm_bindgen]
    pub fn get_dialogs(
        &self,
        limit: i32,
        offset_date: i32,
        offset_id: i32,
        offset_peer: Option<PeerId>,
    ) -> Promise {
        get_dialogs_promise(limit, offset_date, offset_id, offset_peer)
    }

    /// Query local SDK dialog summaries through the high-level Core dialog API.
    #[wasm_bindgen]
    pub fn get_local_dialogs_page(&self, folder_id: i32, limit: u32, offset: u32) -> Promise {
        get_local_dialogs_page_promise(self.protocol_sdk_api.clone(), folder_id, limit, offset)
    }

    /// Query one local SDK dialog summary by peer.
    #[wasm_bindgen]
    pub fn get_local_dialog(&self, peer: PeerId) -> Promise {
        get_local_dialog_promise(self.protocol_sdk_api.clone(), peer)
    }

    /// Query one local SDK dialog summary by composite dialog id.
    #[wasm_bindgen]
    pub fn get_local_dialog_by_id(&self, dialog_id: DialogId) -> Promise {
        get_local_dialog_by_id_promise(self.protocol_sdk_api.clone(), dialog_id)
    }

    /// Raw query helper for `messages.getDialogs` with detailed payload.
    #[wasm_bindgen]
    pub fn get_dialogs_details(
        &self,
        limit: i32,
        offset_date: i32,
        offset_id: i32,
        offset_peer: Option<PeerId>,
    ) -> Promise {
        get_dialogs_details_promise(limit, offset_date, offset_id, offset_peer)
    }

    /// Diagnostic raw query helper for `messages.getHistory`.
    ///
    /// Application history loading should use `get_message_history`, which
    /// routes through the core hole-aware SDK API and closes local message
    /// holes after remote recovery.
    #[wasm_bindgen]
    pub fn get_history(&self, peer: PeerId, limit: i32, offset_id: i32) -> Promise {
        get_history_promise(peer, limit, offset_id)
    }

    /// Raw query helper for `messages.getMessages`.
    #[wasm_bindgen]
    pub fn get_messages(&self, message_ids: Vec<i32>) -> Promise {
        get_messages_promise(message_ids)
    }

    /// Raw query helper for `messages.getChats`.
    #[wasm_bindgen]
    pub fn get_chats(&self, chat_ids: Vec<i64>) -> Promise {
        get_chats_promise(chat_ids)
    }

    /// Raw query helper for `messages.getFullChat`.
    #[wasm_bindgen]
    pub fn get_full_chat(&self, chat_id: i64) -> Promise {
        get_full_chat_promise(chat_id)
    }

    /// Raw query helper for `messages.getCommonChats`.
    #[wasm_bindgen]
    pub fn get_common_chats(&self, user_id: i64, limit: i32, max_id: i64) -> Promise {
        get_common_chats_promise(user_id, limit, max_id)
    }

    /// Raw query helper for `messages.getWebPage`.
    #[wasm_bindgen]
    pub fn get_web_page(&self, url: String, hash: i32) -> Promise {
        get_web_page_promise(url, hash)
    }

    /// Raw query helper for `messages.getWebPagePreview`.
    #[wasm_bindgen]
    pub fn get_web_page_preview(&self, message: String) -> Promise {
        get_web_page_preview_promise(message)
    }

    /// Raw query helper for `messages.getOnlines`.
    #[wasm_bindgen]
    pub fn get_onlines(&self, peer: PeerId) -> Promise {
        get_onlines_promise(peer)
    }

    /// Raw query helper for `messages.getEmojiURL`.
    #[wasm_bindgen]
    pub fn get_emoji_url(&self, lang_code: String) -> Promise {
        get_emoji_url_promise(lang_code)
    }

    /// Raw query helper for `messages.getRecentLocations`.
    #[wasm_bindgen]
    pub fn get_recent_locations(&self, peer: PeerId, limit: i32, hash: i64) -> Promise {
        get_recent_locations_promise(peer, limit, hash)
    }

    /// Raw query helper for `messages.getPeerSettings`.
    #[wasm_bindgen]
    pub fn get_peer_settings(&self, peer: PeerId) -> Promise {
        get_peer_settings_promise(peer)
    }

    /// Raw query helper for `messages.getMessagesViews`.
    #[wasm_bindgen]
    pub fn get_messages_views(
        &self,
        peer: PeerId,
        message_ids: Vec<i64>,
        increment: bool,
    ) -> Promise {
        get_messages_views_promise(peer, message_ids, increment)
    }

    /// Raw query helper for `messages.getReplies`.
    #[wasm_bindgen]
    pub fn get_replies(&self, peer: PeerId, msg_id: i64, limit: i32, offset_id: i32) -> Promise {
        get_replies_promise(peer, msg_id, limit, offset_id)
    }

    /// Raw query helper for `messages.getDiscussionMessage`.
    #[wasm_bindgen]
    pub fn get_discussion_message(&self, peer: PeerId, msg_id: i64) -> Promise {
        get_discussion_message_promise(peer, msg_id)
    }

    /// Raw query helper for `messages.getUnreadMentions`.
    #[wasm_bindgen]
    pub fn get_unread_mentions(
        &self,
        peer: PeerId,
        limit: i32,
        offset_id: i32,
        top_msg_id: Option<i32>,
    ) -> Promise {
        get_unread_mentions_promise(peer, limit, offset_id, top_msg_id)
    }

    /// Raw query helper for `messages.getPeerDialogs`.
    #[wasm_bindgen]
    pub fn get_peer_dialogs(&self, peer: PeerId) -> Promise {
        get_peer_dialogs_promise(peer)
    }

    /// Raw query helper for `messages.getDialogFilters`.
    #[wasm_bindgen]
    pub fn get_dialog_filters(&self) -> Promise {
        get_dialog_filters_promise()
    }

    /// Raw query helper for `messages.getDialogUnreadMarks`.
    #[wasm_bindgen]
    pub fn get_dialog_unread_marks(&self) -> Promise {
        get_dialog_unread_marks_promise()
    }

    /// Raw query helper for `messages.getSavedDialogs`.
    #[wasm_bindgen]
    pub fn get_saved_dialogs(&self, limit: i32, hash: i64) -> Promise {
        get_saved_dialogs_promise(limit, hash)
    }

    /// Raw query helper for `messages.getSavedDialogsByID`.
    #[wasm_bindgen]
    pub fn get_saved_dialogs_by_id(&self, peer: PeerId) -> Promise {
        get_saved_dialogs_by_id_promise(peer)
    }

    /// Raw query helper for `messages.getPinnedDialogs`.
    #[wasm_bindgen]
    pub fn get_pinned_dialogs(&self, folder_id: i32) -> Promise {
        get_pinned_dialogs_promise(folder_id)
    }

    /// Raw query helper for `messages.toggleDialogPin`.
    #[wasm_bindgen]
    pub fn toggle_dialog_pin(&self, peer: PeerId, pinned: bool) -> Promise {
        toggle_dialog_pin_promise(peer, pinned)
    }

    /// Reorders pinned dialogs. A forced empty order clears Wire2 pins in folder zero.
    #[wasm_bindgen]
    pub fn reorder_pinned_dialogs(
        &self,
        order: Vec<PeerId>,
        folder_id: i32,
        force: bool,
    ) -> Promise {
        reorder_pinned_dialogs_promise(order, folder_id, force)
    }

    /// Raw query helper for `messages.unpinAllMessages`.
    #[wasm_bindgen]
    pub fn unpin_all_messages(
        &self,
        peer: PeerId,
        top_msg_id: Option<i32>,
        saved_peer_id: Option<PeerId>,
    ) -> Promise {
        unpin_all_messages_promise(peer, top_msg_id, saved_peer_id)
    }

    /// Query chat list summary (`chat.getList`).
    #[wasm_bindgen]
    pub fn get_chat_list_summary(
        &self,
        page: i32,
        page_size: i32,
        query: Option<String>,
    ) -> Promise {
        get_chat_list_summary_promise(page, page_size, query)
    }

    /// Delete chat (`chat.delete`).
    #[wasm_bindgen]
    pub fn delete_chat(&self, chat_id: i64, hard_delete: Option<bool>) -> Promise {
        delete_chat_promise(chat_id, hard_delete)
    }

    /// Update chat settings (`chat.updateSettings`).
    #[wasm_bindgen]
    #[allow(clippy::too_many_arguments)]
    pub fn update_chat_settings(
        &self,
        chat_id: i64,
        title: Option<String>,
        description: Option<String>,
        mute: Option<bool>,
        pinned: Option<bool>,
        archived: Option<bool>,
    ) -> Promise {
        update_chat_settings_promise(chat_id, title, description, mute, pinned, archived)
    }

    /// Check chatlist invite availability (`chatlists.checkChatlistInvite`).
    #[wasm_bindgen]
    pub fn chatlists_check_chatlist_invite(&self, slug: String) -> Promise {
        chatlists_check_chatlist_invite_promise(slug)
    }

    /// Export chatlist invite (`chatlists.exportChatlistInvite`).
    #[wasm_bindgen]
    pub fn chatlists_export_chatlist_invite(
        &self,
        filter_id: i32,
        title: String,
        peers: Vec<PeerId>,
    ) -> Promise {
        chatlists_export_chatlist_invite_promise(filter_id, title, peers)
    }

    /// Get exported chatlist invites count (`chatlists.getExportedInvites`).
    #[wasm_bindgen]
    pub fn chatlists_get_exported_invites_count(&self, filter_id: i32) -> Promise {
        chatlists_get_exported_invites_count_promise(filter_id)
    }

    /// Get missing peers count from chatlist updates (`chatlists.getChatlistUpdates`).
    #[wasm_bindgen]
    pub fn chatlists_get_chatlist_updates_missing_peers_count(&self, filter_id: i32) -> Promise {
        chatlists_get_chatlist_updates_missing_peers_count_promise(filter_id)
    }

    /// Leave chatlist for peers (`chatlists.leaveChatlist`).
    #[wasm_bindgen]
    pub fn chatlists_leave_chatlist(&self, filter_id: i32, peers: Vec<PeerId>) -> Promise {
        chatlists_leave_chatlist_promise(filter_id, peers)
    }

    /// Delete one exported chatlist invite (`chatlists.deleteExportedInvite`).
    #[wasm_bindgen]
    pub fn chatlists_delete_exported_invite(&self, filter_id: i32, slug: String) -> Promise {
        chatlists_delete_exported_invite_promise(filter_id, slug)
    }

    /// Edit one exported chatlist invite (`chatlists.editExportedInvite`).
    #[wasm_bindgen]
    pub fn chatlists_edit_exported_invite(
        &self,
        filter_id: i32,
        slug: String,
        title: Option<String>,
        peers: Vec<PeerId>,
    ) -> Promise {
        chatlists_edit_exported_invite_promise(filter_id, slug, title, peers)
    }

    /// Join chatlist by invite slug (`chatlists.joinChatlistInvite`).
    #[wasm_bindgen]
    pub fn chatlists_join_chatlist_invite(&self, slug: String, peers: Vec<PeerId>) -> Promise {
        chatlists_join_chatlist_invite_promise(slug, peers)
    }

    /// Join chatlist missing updates (`chatlists.joinChatlistUpdates`).
    #[wasm_bindgen]
    pub fn chatlists_join_chatlist_updates(&self, filter_id: i32, peers: Vec<PeerId>) -> Promise {
        chatlists_join_chatlist_updates_promise(filter_id, peers)
    }

    /// Hide chatlist updates (`chatlists.hideChatlistUpdates`).
    #[wasm_bindgen]
    pub fn chatlists_hide_chatlist_updates(&self, filter_id: i32) -> Promise {
        chatlists_hide_chatlist_updates_promise(filter_id)
    }

    /// Get leave-chatlist suggestions count (`chatlists.getLeaveChatlistSuggestions`).
    #[wasm_bindgen]
    pub fn chatlists_get_leave_chatlist_suggestions_count(&self, filter_id: i32) -> Promise {
        chatlists_get_leave_chatlist_suggestions_count_promise(filter_id)
    }

    /// Move one peer into a folder (`folders.editPeerFolders`).
    #[wasm_bindgen]
    pub fn folders_edit_peer_folder(&self, peer: PeerId, folder_id: i32) -> Promise {
        folders_edit_peer_folder_promise(peer, folder_id)
    }

    /// Query saved dialogs count in chat/channel peer (`messages.getSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_peer_saved_dialogs_count(&self, peer: PeerId, limit: i32, hash: i64) -> Promise {
        get_peer_saved_dialogs_count_promise(peer, limit, hash)
    }

    /// Query saved dialogs count by id in chat/channel peer (`messages.getSavedDialogsByID`).
    #[wasm_bindgen]
    pub fn get_peer_saved_dialogs_by_id_count(&self, peer: PeerId) -> Promise {
        get_peer_saved_dialogs_by_id_count_promise(peer)
    }

    /// Query saved dialogs summary by id in chat/channel peer (`messages.getSavedDialogsByID`).
    #[wasm_bindgen]
    pub fn get_peer_saved_dialogs_by_id_summary(&self, peer: PeerId) -> Promise {
        get_peer_saved_dialogs_by_id_summary_promise(peer)
    }

    /// Query saved dialogs summary in chat/channel peer (`messages.getSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_peer_saved_dialogs_summary(&self, peer: PeerId, limit: i32, hash: i64) -> Promise {
        get_peer_saved_dialogs_summary_promise(peer, limit, hash)
    }

    /// Query saved dialogs summary (`messages.getSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_saved_dialogs_summary(&self, limit: i32, hash: i64) -> Promise {
        get_saved_dialogs_summary_promise(limit, hash)
    }

    /// Query saved dialogs count (`messages.getSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_saved_dialogs_count(&self, limit: i32, hash: i64) -> Promise {
        get_saved_dialogs_count_promise(limit, hash)
    }

    /// Query pinned saved dialogs count (`messages.getPinnedSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_pinned_saved_dialogs_count(&self) -> Promise {
        get_pinned_saved_dialogs_count_promise()
    }

    /// Query pinned saved dialogs summary (`messages.getPinnedSavedDialogs`).
    #[wasm_bindgen]
    pub fn get_pinned_saved_dialogs_summary(&self) -> Promise {
        get_pinned_saved_dialogs_summary_promise()
    }

    /// Toggle one peer pin state in saved dialogs (`messages.toggleSavedDialogPin`).
    #[wasm_bindgen]
    pub fn toggle_peer_saved_dialog_pin(&self, peer: PeerId, pinned: bool) -> Promise {
        toggle_peer_saved_dialog_pin_promise(peer, pinned)
    }

    /// Reorder pinned saved dialogs (`messages.reorderPinnedSavedDialogs`).
    #[wasm_bindgen]
    pub fn reorder_pinned_saved_dialogs(&self, order: Vec<PeerId>, force: bool) -> Promise {
        reorder_pinned_saved_dialogs_promise(order, force)
    }

    /// Search sticker sets and return matched set count (`messages.searchStickerSets`).
    #[wasm_bindgen]
    pub fn search_sticker_sets_count(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> Promise {
        search_sticker_sets_count_promise(query, exclude_featured, hash)
    }

    /// Search sticker sets and return structured summaries (`messages.searchStickerSets`).
    #[wasm_bindgen]
    pub fn search_sticker_sets_summary(
        &self,
        query: String,
        exclude_featured: bool,
        hash: i64,
    ) -> Promise {
        search_sticker_sets_summary_promise(query, exclude_featured, hash)
    }

    /// Clear recent stickers (`messages.clearRecentStickers`).
    #[wasm_bindgen]
    pub fn clear_recent_stickers(&self, attached: bool) -> Promise {
        clear_recent_stickers_promise(attached)
    }

    /// Query recent stickers count (`messages.getRecentStickers`).
    #[wasm_bindgen]
    pub fn get_recent_stickers_count(&self, attached: bool, hash: i64) -> Promise {
        get_recent_stickers_count_promise(attached, hash)
    }

    /// Query recent stickers summary (`messages.getRecentStickers`).
    #[wasm_bindgen]
    pub fn get_recent_stickers_summary(&self, attached: bool, hash: i64) -> Promise {
        get_recent_stickers_summary_promise(attached, hash)
    }

    /// Query all stickers count (`messages.getAllStickers`).
    #[wasm_bindgen]
    pub fn get_all_stickers_count(&self, hash: i64) -> Promise {
        get_all_stickers_count_promise(hash)
    }

    /// Query all stickers summary (`messages.getAllStickers`).
    #[wasm_bindgen]
    pub fn get_all_stickers_summary(&self, hash: i64) -> Promise {
        get_all_stickers_summary_promise(hash)
    }

    /// Query one sticker set document count (`messages.getStickerSet`).
    #[wasm_bindgen]
    pub fn get_sticker_set_documents_count(&self, short_name: String, hash: i32) -> Promise {
        get_sticker_set_documents_count_promise(short_name, hash)
    }

    /// Query one sticker set document summary (`messages.getStickerSet`).
    #[wasm_bindgen]
    pub fn get_sticker_set_documents_summary(&self, short_name: String, hash: i32) -> Promise {
        get_sticker_set_documents_summary_promise(short_name, hash)
    }

    /// Query saved GIFs count (`messages.getSavedGifs`).
    #[wasm_bindgen]
    pub fn get_saved_gifs_count(&self, hash: i64) -> Promise {
        get_saved_gifs_count_promise(hash)
    }

    /// Query saved GIFs summary (`messages.getSavedGifs`).
    #[wasm_bindgen]
    pub fn get_saved_gifs_summary(&self, hash: i64) -> Promise {
        get_saved_gifs_summary_promise(hash)
    }

    /// Query faved stickers count (`messages.getFavedStickers`).
    #[wasm_bindgen]
    pub fn get_faved_stickers_count(&self, hash: i64) -> Promise {
        get_faved_stickers_count_promise(hash)
    }

    /// Query faved stickers summary (`messages.getFavedStickers`).
    #[wasm_bindgen]
    pub fn get_faved_stickers_summary(&self, hash: i64) -> Promise {
        get_faved_stickers_summary_promise(hash)
    }

    /// Save/unsave one recent sticker (`messages.saveRecentSticker`).
    #[wasm_bindgen]
    pub fn save_recent_sticker(
        &self,
        attached: bool,
        document_id: i64,
        document_access_hash: i64,
        unsave: bool,
    ) -> Promise {
        save_recent_sticker_promise(attached, document_id, document_access_hash, unsave)
    }

    /// Query attached sticker set count for one media document (`messages.getAttachedStickers`).
    #[wasm_bindgen]
    pub fn get_attached_stickers_count(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> Promise {
        get_attached_stickers_count_promise(document_id, document_access_hash)
    }

    /// Query attached sticker set summary for one media document (`messages.getAttachedStickers`).
    #[wasm_bindgen]
    pub fn get_attached_stickers_summary(
        &self,
        document_id: i64,
        document_access_hash: i64,
    ) -> Promise {
        get_attached_stickers_summary_promise(document_id, document_access_hash)
    }

    /// Query featured stickers count (`messages.getFeaturedStickers`).
    #[wasm_bindgen]
    pub fn get_featured_stickers_count(&self, hash: i64) -> Promise {
        get_featured_stickers_count_promise(hash)
    }

    /// Query featured stickers summary (`messages.getFeaturedStickers`).
    #[wasm_bindgen]
    pub fn get_featured_stickers_summary(&self, hash: i64) -> Promise {
        get_featured_stickers_summary_promise(hash)
    }

    /// Query old featured stickers count (`messages.getOldFeaturedStickers`).
    #[wasm_bindgen]
    pub fn get_old_featured_stickers_count(&self, offset: i32, limit: i32, hash: i64) -> Promise {
        get_old_featured_stickers_count_promise(offset, limit, hash)
    }

    /// Query old featured stickers summary (`messages.getOldFeaturedStickers`).
    #[wasm_bindgen]
    pub fn get_old_featured_stickers_summary(&self, offset: i32, limit: i32, hash: i64) -> Promise {
        get_old_featured_stickers_summary_promise(offset, limit, hash)
    }

    /// Query archived stickers count (`messages.getArchivedStickers`).
    #[wasm_bindgen]
    pub fn get_archived_stickers_count(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> Promise {
        get_archived_stickers_count_promise(masks, emojis, offset_id, limit)
    }

    /// Query archived stickers summary (`messages.getArchivedStickers`).
    #[wasm_bindgen]
    pub fn get_archived_stickers_summary(
        &self,
        masks: bool,
        emojis: bool,
        offset_id: i64,
        limit: i32,
    ) -> Promise {
        get_archived_stickers_summary_promise(masks, emojis, offset_id, limit)
    }

    /// Mark featured sticker sets as read (`messages.readFeaturedStickers`).
    #[wasm_bindgen]
    pub fn read_featured_stickers(&self, sticker_set_ids: Vec<i64>) -> Promise {
        read_featured_stickers_promise(sticker_set_ids)
    }

    /// Query mask stickers count (`messages.getMaskStickers`).
    #[wasm_bindgen]
    pub fn get_mask_stickers_count(&self, hash: i64) -> Promise {
        get_mask_stickers_count_promise(hash)
    }

    /// Query mask stickers summary (`messages.getMaskStickers`).
    #[wasm_bindgen]
    pub fn get_mask_stickers_summary(&self, hash: i64) -> Promise {
        get_mask_stickers_summary_promise(hash)
    }

    /// Query emoji stickers count (`messages.getEmojiStickers`).
    #[wasm_bindgen]
    pub fn get_emoji_stickers_count(&self, hash: i64) -> Promise {
        get_emoji_stickers_count_promise(hash)
    }

    /// Query emoji stickers summary (`messages.getEmojiStickers`).
    #[wasm_bindgen]
    pub fn get_emoji_stickers_summary(&self, hash: i64) -> Promise {
        get_emoji_stickers_summary_promise(hash)
    }

    /// Query featured emoji stickers count (`messages.getFeaturedEmojiStickers`).
    #[wasm_bindgen]
    pub fn get_featured_emoji_stickers_count(&self, hash: i64) -> Promise {
        get_featured_emoji_stickers_count_promise(hash)
    }

    /// Query featured emoji stickers summary (`messages.getFeaturedEmojiStickers`).
    #[wasm_bindgen]
    pub fn get_featured_emoji_stickers_summary(&self, hash: i64) -> Promise {
        get_featured_emoji_stickers_summary_promise(hash)
    }

    /// Query custom emoji document count (`messages.getCustomEmojiDocuments`).
    #[wasm_bindgen]
    pub fn get_custom_emoji_documents_count(&self, document_ids: Vec<i64>) -> Promise {
        get_custom_emoji_documents_count_promise(document_ids)
    }

    /// Query custom emoji document summary (`messages.getCustomEmojiDocuments`).
    #[wasm_bindgen]
    pub fn get_custom_emoji_documents_summary(&self, document_ids: Vec<i64>) -> Promise {
        get_custom_emoji_documents_summary_promise(document_ids)
    }

    /// Query emoji groups count (`messages.getEmojiGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_groups_count(&self, hash: i32) -> Promise {
        get_emoji_groups_count_promise(hash)
    }

    /// Query emoji groups summary (`messages.getEmojiGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_groups_summary(&self, hash: i32) -> Promise {
        get_emoji_groups_summary_promise(hash)
    }

    /// Query emoji status groups count (`messages.getEmojiStatusGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_status_groups_count(&self, hash: i32) -> Promise {
        get_emoji_status_groups_count_promise(hash)
    }

    /// Query emoji status groups summary (`messages.getEmojiStatusGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_status_groups_summary(&self, hash: i32) -> Promise {
        get_emoji_status_groups_summary_promise(hash)
    }

    /// Query top reactions count (`messages.getTopReactions`).
    #[wasm_bindgen]
    pub fn get_top_reactions_count(&self, limit: i32, hash: i64) -> Promise {
        get_top_reactions_count_promise(limit, hash)
    }

    /// Query top reactions summary (`messages.getTopReactions`).
    #[wasm_bindgen]
    pub fn get_top_reactions_summary(&self, limit: i32, hash: i64) -> Promise {
        get_top_reactions_summary_promise(limit, hash)
    }

    /// Query recent reactions count (`messages.getRecentReactions`).
    #[wasm_bindgen]
    pub fn get_recent_reactions_count(&self, limit: i32, hash: i64) -> Promise {
        get_recent_reactions_count_promise(limit, hash)
    }

    /// Query recent reactions summary (`messages.getRecentReactions`).
    #[wasm_bindgen]
    pub fn get_recent_reactions_summary(&self, limit: i32, hash: i64) -> Promise {
        get_recent_reactions_summary_promise(limit, hash)
    }

    /// Query default tag reactions count (`messages.getDefaultTagReactions`).
    #[wasm_bindgen]
    pub fn get_default_tag_reactions_count(&self, hash: i64) -> Promise {
        get_default_tag_reactions_count_promise(hash)
    }

    /// Query default tag reactions summary (`messages.getDefaultTagReactions`).
    #[wasm_bindgen]
    pub fn get_default_tag_reactions_summary(&self, hash: i64) -> Promise {
        get_default_tag_reactions_summary_promise(hash)
    }

    /// Query emoji profile photo groups count (`messages.getEmojiProfilePhotoGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_profile_photo_groups_count(&self, hash: i32) -> Promise {
        get_emoji_profile_photo_groups_count_promise(hash)
    }

    /// Query emoji profile photo groups summary (`messages.getEmojiProfilePhotoGroups`).
    #[wasm_bindgen]
    pub fn get_emoji_profile_photo_groups_summary(&self, hash: i32) -> Promise {
        get_emoji_profile_photo_groups_summary_promise(hash)
    }

    /// Query custom emoji search count (`messages.searchCustomEmoji`).
    #[wasm_bindgen]
    pub fn search_custom_emoji_count(&self, emoticon: String, hash: i64) -> Promise {
        search_custom_emoji_count_promise(emoticon, hash)
    }

    /// Query custom emoji search summary (`messages.searchCustomEmoji`).
    #[wasm_bindgen]
    pub fn search_custom_emoji_summary(&self, emoticon: String, hash: i64) -> Promise {
        search_custom_emoji_summary_promise(emoticon, hash)
    }

    /// Clear all drafts (`messages.clearAllDrafts`).
    #[wasm_bindgen]
    pub fn clear_all_drafts(&self) -> Promise {
        clear_all_drafts_promise()
    }

    /// Clear recent reactions (`messages.clearRecentReactions`).
    #[wasm_bindgen]
    pub fn clear_recent_reactions(&self) -> Promise {
        clear_recent_reactions_promise()
    }

    /// Request one legacy secret chat (`messages.requestEncryption`).
    #[wasm_bindgen]
    pub fn messages_request_encryption(
        &self,
        user_id: i64,
        random_id: i64,
        g_a: Vec<u8>,
    ) -> Promise {
        messages_request_encryption_promise(user_id, random_id, g_a)
    }

    /// Accept one legacy secret chat (`messages.acceptEncryption`).
    #[wasm_bindgen]
    pub fn messages_accept_encryption(
        &self,
        chat_id: i32,
        access_hash: i64,
        g_b: Vec<u8>,
        key_fingerprint: i64,
    ) -> Promise {
        messages_accept_encryption_promise(chat_id, access_hash, g_b, key_fingerprint)
    }

    /// Discard one legacy secret chat (`messages.discardEncryption`).
    #[wasm_bindgen]
    pub fn messages_discard_encryption(&self, chat_id: i32, delete_history: bool) -> Promise {
        messages_discard_encryption_promise(chat_id, delete_history)
    }

    /// Send legacy secret typing (`messages.setEncryptedTyping`).
    #[wasm_bindgen]
    pub fn messages_set_encrypted_typing(
        &self,
        chat_id: i32,
        access_hash: i64,
        is_typing: bool,
    ) -> Promise {
        messages_set_encrypted_typing_promise(chat_id, access_hash, is_typing)
    }

    /// Read legacy secret history (`messages.readEncryptedHistory`).
    #[wasm_bindgen]
    pub fn messages_read_encrypted_history(
        &self,
        chat_id: i32,
        access_hash: i64,
        max_date: i32,
    ) -> Promise {
        messages_read_encrypted_history_promise(chat_id, access_hash, max_date)
    }

    /// Send legacy secret message (`messages.sendEncrypted`).
    #[wasm_bindgen]
    pub fn messages_send_encrypted(
        &self,
        chat_id: i32,
        access_hash: i64,
        random_id: i64,
        data: Vec<u8>,
    ) -> Promise {
        messages_send_encrypted_promise(chat_id, access_hash, random_id, data)
    }

    /// Send legacy secret file message (`messages.sendEncryptedFile`).
    #[wasm_bindgen]
    pub fn messages_send_encrypted_file(
        &self,
        chat_id: i32,
        access_hash: i64,
        random_id: i64,
        data: Vec<u8>,
        file_id: String,
        key_fingerprint: i32,
    ) -> Promise {
        messages_send_encrypted_file_promise(
            chat_id,
            access_hash,
            random_id,
            data,
            file_id,
            key_fingerprint,
        )
    }

    /// Send legacy secret service message (`messages.sendEncryptedService`).
    #[wasm_bindgen]
    pub fn messages_send_encrypted_service(
        &self,
        chat_id: i32,
        access_hash: i64,
        random_id: i64,
        data: Vec<u8>,
    ) -> Promise {
        messages_send_encrypted_service_promise(chat_id, access_hash, random_id, data)
    }

    /// Upload encrypted file metadata (`messages.uploadEncryptedFile`).
    #[wasm_bindgen]
    pub fn upload_encrypted_file(
        &self,
        encrypted_chat_id: i32,
        encrypted_chat_access_hash: i64,
        backend_file_id: String,
        key_fingerprint: i32,
    ) -> Promise {
        upload_encrypted_file_promise(
            encrypted_chat_id,
            encrypted_chat_access_hash,
            backend_file_id,
            key_fingerprint,
        )
    }

    /// Mark discussion as read for one message (`messages.readDiscussion`).
    #[wasm_bindgen]
    pub fn read_peer_discussion(&self, peer: PeerId, msg_id: i64, read_max_id: i64) -> Promise {
        read_peer_discussion_promise(peer, msg_id, read_max_id)
    }

    /// Join a channel peer (`channels.joinChannel`).
    #[wasm_bindgen]
    pub fn join_channel_peer(&self, peer: PeerId) -> Promise {
        join_channel_peer_promise(peer)
    }

    /// Leave a channel peer (`channels.leaveChannel`).
    #[wasm_bindgen]
    pub fn leave_channel_peer(&self, peer: PeerId) -> Promise {
        leave_channel_peer_promise(peer)
    }

    /// Toggle channel join request (`channels.toggleJoinRequest`).
    #[wasm_bindgen]
    pub fn toggle_channel_join_request(&self, peer: PeerId, enabled: bool) -> Promise {
        toggle_channel_join_request_promise(peer, enabled)
    }

    /// Query contact statuses (`contacts.getStatuses`).
    #[wasm_bindgen]
    pub fn contacts_get_statuses(&self) -> Promise {
        contacts_get_statuses_promise()
    }

    /// Query contacts list (`contacts.getContacts`).
    #[wasm_bindgen]
    pub fn contacts_get_contacts(&self, hash: i64) -> Promise {
        contacts_get_contacts_promise(hash)
    }

    /// Search contacts (`contacts.search`).
    #[wasm_bindgen]
    pub fn contacts_search(&self, q: String, limit: i32) -> Promise {
        contacts_search_promise(self.protocol_runtime.clone(), q, limit)
    }

    /// Import contacts by user ids (`contacts.importContacts`).
    #[wasm_bindgen]
    pub fn contacts_import_contacts(&self, user_ids: Vec<i64>) -> Promise {
        contacts_import_contacts_promise(user_ids)
    }

    /// Delete contacts by user ids (`contacts.deleteContacts`).
    #[wasm_bindgen]
    pub fn contacts_delete_contacts(&self, user_ids: Vec<i64>) -> Promise {
        contacts_delete_contacts_promise(user_ids)
    }

    /// Block one user peer (`contacts.block`).
    #[wasm_bindgen]
    pub fn contacts_block(&self, peer: PeerId, my_stories_from: bool) -> Promise {
        contacts_block_promise(peer, my_stories_from)
    }

    /// Unblock one user peer (`contacts.unblock`).
    #[wasm_bindgen]
    pub fn contacts_unblock(&self, peer: PeerId) -> Promise {
        contacts_unblock_promise(peer)
    }

    /// Query blocked users (`contacts.getBlocked`).
    #[wasm_bindgen]
    pub fn contacts_get_blocked(&self, offset: i32, limit: i32) -> Promise {
        contacts_get_blocked_promise(offset, limit)
    }

    /// Query full user profile (`users.getFullUser`).
    #[wasm_bindgen]
    pub fn users_get_full_user(&self, peer: PeerId) -> Promise {
        users_get_full_user_promise(peer)
    }

    /// Query participants summary in one channel (`channels.getParticipants`).
    #[wasm_bindgen]
    pub fn get_channel_participants_summary(
        &self,
        peer: PeerId,
        limit: i32,
        offset: i32,
        hash: i64,
    ) -> Promise {
        get_channel_participants_summary_promise(peer, limit, offset, hash)
    }

    /// Query one participant summary in one channel (`channels.getParticipant`).
    #[wasm_bindgen]
    pub fn get_channel_participant_summary(
        &self,
        peer: PeerId,
        participant_user_id: i64,
    ) -> Promise {
        get_channel_participant_summary_promise(peer, participant_user_id)
    }

    /// Query one participant (`channels.getParticipant`).
    #[wasm_bindgen]
    pub fn get_channel_participant(&self, peer: PeerId, participant_user_id: i64) -> Promise {
        get_channel_participant_promise(peer, participant_user_id)
    }

    /// Set or clear channel stickers (`channels.setStickers`).
    ///
    /// Pass `None` or empty string to clear.
    #[wasm_bindgen]
    pub fn set_channel_stickers(&self, peer: PeerId, short_name: Option<String>) -> Promise {
        set_channel_stickers_promise(peer, short_name)
    }

    /// Report spam in channel (`channels.reportSpam`).
    #[wasm_bindgen]
    pub fn report_channel_spam(
        &self,
        peer: &PeerId,
        target_user_id: i64,
        message_ids: Vec<i64>,
    ) -> Promise {
        let (channel_id, channel_access_hash) = match require_channel_peer(peer, "peer") {
            Ok(channel) => channel,
            Err(error) => return Promise::reject(&error),
        };
        report_channel_spam_promise(channel_id, channel_access_hash, target_user_id, message_ids)
    }

    /// Report anti-spam false positive (`channels.reportAntiSpamFalsePositive`).
    #[wasm_bindgen]
    pub fn report_channel_antispam_false_positive(&self, peer: &PeerId, msg_id: i64) -> Promise {
        let (channel_id, channel_access_hash) = match require_channel_peer(peer, "peer") {
            Ok(channel) => channel,
            Err(error) => return Promise::reject(&error),
        };
        report_channel_antispam_false_positive_promise(channel_id, channel_access_hash, msg_id)
    }

    /// Invite users to channel (`channels.inviteToChannel`).
    #[wasm_bindgen]
    pub fn invite_to_channel(&self, peer: PeerId, user_ids: Vec<i64>) -> Promise {
        invite_to_channel_promise(peer, user_ids)
    }

    /// Edit one channel admin (`channels.editAdmin`).
    #[wasm_bindgen]
    pub fn edit_channel_admin(
        &self,
        peer: PeerId,
        target_user_id: i64,
        make_admin: bool,
        rank: Option<String>,
    ) -> Promise {
        edit_channel_admin_promise(peer, target_user_id, make_admin, rank)
    }

    /// Edit one channel banned state (`channels.editBanned`).
    #[wasm_bindgen]
    pub fn edit_channel_banned(&self, peer: PeerId, target_user_id: i64, banned: bool) -> Promise {
        edit_channel_banned_promise(peer, target_user_id, banned)
    }

    /// Set channel slow mode (`channels.toggleSlowMode`).
    #[wasm_bindgen]
    pub fn set_channel_slow_mode(&self, peer: PeerId, seconds: i32) -> Promise {
        set_channel_slow_mode_promise(peer, seconds)
    }

    /// Toggle channel forum mode (`channels.toggleForum`).
    #[wasm_bindgen]
    pub fn toggle_channel_forum(&self, peer: PeerId, enabled: bool) -> Promise {
        toggle_channel_forum_promise(peer, enabled)
    }

    /// Get compatibility API usage stats for feed-related legacy methods.
    #[wasm_bindgen]
    pub fn get_feed_compat_usage_stats(&self) -> JsValue {
        let send_calls = FEED_COMPAT_SEND_MEDIA_CALLS.load(Ordering::Relaxed);
        let forward_calls = FEED_COMPAT_FORWARD_CALLS.load(Ordering::Relaxed);
        let stats = FeedCompatUsageStats {
            send_feed_media_compat_calls: send_calls,
            forward_messages_from_channel_compat_calls: forward_calls,
            total_compat_calls: send_calls + forward_calls,
        };
        to_js_value(&stats).unwrap_or(JsValue::NULL)
    }

    /// Get SDK hole-aware history metrics for diagnostics.
    #[wasm_bindgen]
    pub fn get_hole_metrics_snapshot(&self) -> JsValue {
        let snapshot = runtime_sdk_api()
            .map(|api| HoleMetricsSnapshot::from(api.hole_metrics_snapshot()))
            .unwrap_or_else(|_| HoleMetricsSnapshot::zero());
        to_js_value(&snapshot).unwrap_or(JsValue::NULL)
    }

    /// Get SDK E2EE/QTS sync metrics for diagnostics.
    #[wasm_bindgen]
    pub fn get_e2ee_metrics_snapshot(&self) -> JsValue {
        let mut snapshot = runtime_sdk_api()
            .map(|api| E2eeMetricsSnapshot::from(api.e2ee_metrics_snapshot()))
            .unwrap_or_else(|_| E2eeMetricsSnapshot::zero());
        let (wasm_rollback_total, wasm_decrypt_failure_total) =
            wasm_e2ee_failure_metrics_snapshot();
        snapshot.e2ee_sync_rollback_total += wasm_rollback_total as f64;
        snapshot.decrypt_failure_total += wasm_decrypt_failure_total as f64;
        to_js_value(&snapshot).unwrap_or(JsValue::NULL)
    }

    /// Reset compatibility API usage stats for feed-related legacy methods.
    #[wasm_bindgen]
    pub fn reset_feed_compat_usage_stats(&self) {
        FEED_COMPAT_SEND_MEDIA_CALLS.store(0, Ordering::Relaxed);
        FEED_COMPAT_FORWARD_CALLS.store(0, Ordering::Relaxed);
    }

    /// Returns verified private history or an authorized basic-group page.
    #[wasm_bindgen(js_name = getHistory, unchecked_return_type = "Promise<Wire2HistoryPage>")]
    pub fn get_envelope_history(
        &self,
        conversation: String,
        #[wasm_bindgen(unchecked_param_type = "Wire2HistoryQuery")] query: JsValue,
    ) -> Promise {
        let instance_api = self.protocol_sdk_api.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let request = envelope_history::request(&conversation, query)?;
            let group = conversation.starts_with("chat:");
            let api = instance_api.lock().await.clone().ok_or_else(|| {
                to_js_sdk_error(
                    "NotReady",
                    "configure the instance's authenticated Wire2 runtime first",
                )
            })?;
            let page = api
                .get_envelope_history(request)
                .await
                .map_err(|error| match error {
                    mp_sdk_core::SdkError { diagnostic: mp_sdk_core::SdkErrorKind::Api { code: 404, .. }, .. } if group => {
                        envelope_history::group_unavailable()
                    }
                    other => envelope_history::history_error(other),
                })?;
            envelope_history::response(&conversation, page)
        })
    }

    /// Marks a canonical Wire2 private dialog as read through the current instance.
    #[wasm_bindgen(js_name = markRead, unchecked_return_type = "Promise<Wire2ReadReceipt>")]
    pub fn mark_envelope_history_read(
        &self,
        conversation: String,
        max_conv_seq: String,
    ) -> Promise {
        let instance_api = self.protocol_sdk_api.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            let request = envelope_history::read_request(&conversation, &max_conv_seq)?;
            let api = instance_api.lock().await.clone().ok_or_else(|| {
                to_js_sdk_error(
                    "NotReady",
                    "configure the instance's authenticated Wire2 runtime first",
                )
            })?;
            let receipt = api
                .mark_envelope_history_read(request)
                .await
                .map_err(envelope_history::history_error)?;
            envelope_history::read_response(receipt)
        })
    }

    /// Get message history
    #[wasm_bindgen]
    pub fn get_message_history(&self, limit: u32, peer_user_id: Option<String>) -> Promise {
        let instance_runtime_state = self.protocol_runtime.clone();
        let instance_sdk_api = self.protocol_sdk_api.clone();
        wasm_bindgen_futures::future_to_promise(async move {
            if limit == 0 {
                return Ok(to_js_value(&Vec::<Message>::new()).unwrap_or(JsValue::NULL));
            }

            let raw_peer = peer_user_id.unwrap_or_default();
            let normalized_peer = raw_peer.trim();
            if normalized_peer.is_empty() {
                log_messaging_warn(
                    "get_message_history: missing peer_user_id, returning empty list",
                );
                return to_js_value(&Vec::<Message>::new()).map_err(|error| {
                    to_js_sdk_error(
                        "SerializationError",
                        format!("failed to serialize empty message history: {}", error),
                    )
                });
            }
            let peer_user_id = resolve_protocol_user_id(normalized_peer)?;
            if peer_user_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "peer_user_id must resolve to a positive user id",
                ));
            }

            let sdk_api = {
                let guard = instance_sdk_api.lock().await;
                guard.clone()
            }
            .ok_or_else(|| {
                to_js_sdk_error(
                    "NotReady",
                    "protocol runtime not configured; call configure_protocol_runtime first",
                )
            })?;
            let runtime_for_difference = {
                let guard = instance_runtime_state.lock().await;
                guard.as_ref().map(|runtime_state| {
                    (
                        runtime_state.runtime.clone(),
                        runtime_state.app_id,
                        runtime_state.protocol_user_id,
                        runtime_state.server_url.clone(),
                    )
                })
            };
            #[cfg(test)]
            let protocol_user_id = runtime_for_difference
                .as_ref()
                .map(|(_, _, protocol_user_id, _)| *protocol_user_id)
                .or_else(test_protocol_runtime_user_id)
                .ok_or_else(|| {
                    to_js_sdk_error(
                        "NotReady",
                        "protocol runtime not configured; call configure_protocol_runtime first",
                    )
                })?;
            #[cfg(not(test))]
            let protocol_user_id = runtime_for_difference
                .as_ref()
                .map(|(_, _, protocol_user_id, _)| *protocol_user_id)
                .ok_or_else(|| {
                    to_js_sdk_error(
                        "NotReady",
                        "protocol runtime not configured; call configure_protocol_runtime first",
                    )
                })?;
            log_messaging_step(&format!(
                "get_message_history: start current_user={} peer_user={} limit={}",
                protocol_user_id, peer_user_id, limit
            ));

            let before_message_id = sdk_api
                .get_dialog_top_message(CORE_PEER_TYPE_USER, peer_user_id)
                .await
                .map_err(map_core_error)?
                .unwrap_or(i32::MAX as i64);

            let app_id = runtime_for_difference
                .as_ref()
                .map(|(_, app_id, _, _)| *app_id)
                .unwrap_or_else(|| sdk_api.app_id());
            let key = WasmHistoryLoadKey {
                app_id,
                protocol_user_id,
                peer_user_id,
                before_message_id,
                limit,
            };
            let notify = Arc::new(tokio::sync::Notify::new());
            let existing = {
                let history_loads = wasm_history_loads();
                let mut in_flight = history_loads.lock().await;
                match in_flight.get(&key) {
                    Some(existing) => Some(existing.clone().notified_owned()),
                    None => {
                        in_flight.insert(key.clone(), notify.clone());
                        None
                    }
                }
            };

            if let Some(existing) = existing {
                log_messaging_step(&format!(
                    "get_message_history: waiting for in-flight history load peer_user={} limit={}",
                    peer_user_id, limit
                ));
                existing.await;
                let local_messages = read_wasm_message_history_from_local_core(
                    sdk_api.as_ref(),
                    protocol_user_id,
                    peer_user_id,
                    limit,
                )
                .await?;
                if !local_messages.is_empty() {
                    return serialize_wasm_message_history(
                        local_messages,
                        protocol_user_id,
                        peer_user_id,
                    );
                }
                return load_wasm_message_history_from_core(
                    sdk_api,
                    runtime_for_difference,
                    protocol_user_id,
                    peer_user_id,
                    before_message_id,
                    limit,
                )
                .await;
            }

            let result = load_wasm_message_history_from_core(
                sdk_api,
                runtime_for_difference,
                protocol_user_id,
                peer_user_id,
                before_message_id,
                limit,
            )
            .await;
            {
                let history_loads = wasm_history_loads();
                let mut in_flight = history_loads.lock().await;
                in_flight.remove(&key);
            }
            notify.notify_waiters();
            result
        })
    }

    /// Search messages by text content in one peer history.
    #[wasm_bindgen]
    pub fn search_messages(
        &self,
        query: String,
        limit: u32,
        peer_user_id: Option<String>,
    ) -> Promise {
        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            let normalized_query = query.trim().to_lowercase();
            if normalized_query.is_empty() || limit == 0 {
                return to_js_value(&Vec::<Message>::new()).map_err(|error| {
                    to_js_sdk_error(
                        "SerializationError",
                        format!("failed to serialize empty search result: {}", error),
                    )
                });
            }

            let raw_peer = peer_user_id.unwrap_or_default();
            let normalized_peer = raw_peer.trim();
            if normalized_peer.is_empty() {
                return to_js_value(&Vec::<Message>::new()).map_err(|error| {
                    to_js_sdk_error(
                        "SerializationError",
                        format!("failed to serialize empty search result: {}", error),
                    )
                });
            }
            let peer_user_id = resolve_protocol_user_id(normalized_peer)?;
            if peer_user_id <= 0 {
                return Err(to_js_sdk_error(
                    "InvalidInput",
                    "peer_user_id must resolve to a positive user id",
                ));
            }

            let (runtime, app_id, protocol_user_id, server_url) = {
                let guard = runtime_state.lock().await;
                let runtime_state = guard.as_ref().ok_or_else(|| {
                    to_js_sdk_error(
                        "NotReady",
                        "protocol runtime not configured; call configure_protocol_runtime first",
                    )
                })?;
                (
                    runtime_state.runtime.clone(),
                    runtime_state.app_id,
                    runtime_state.protocol_user_id,
                    runtime_state.server_url.clone(),
                )
            };

            let session = AccountSession::from_runtime(protocol_user_id, &runtime);
            let history_limit = std::cmp::min(limit.saturating_mul(5).max(50), 500);
            let response = session
                .messages_get_history_page(
                    to_protocol_user_input_peer(peer_user_id, 0),
                    i32::try_from(history_limit).unwrap_or(i32::MAX),
                    0,
                )
                .await
                .map_err(map_core_error)?;
            let mut messages = collect_private_history_messages(response, protocol_user_id);
            messages.retain(|message| {
                message
                    .content
                    .to_lowercase()
                    .contains(normalized_query.as_str())
            });
            messages.truncate(limit as usize);
            persist_runtime_updates_state(&runtime, server_url.as_str(), app_id, protocol_user_id);

            to_js_value(&messages).map_err(|error| {
                to_js_sdk_error(
                    "SerializationError",
                    format!("failed to serialize search result: {}", error),
                )
            })
        })
    }

    /// Poll updates.difference once and dispatch recovered messages to listener callback.
    #[wasm_bindgen]
    pub fn poll_updates(&self) -> Promise {
        poll_updates_promise(self.message_callback.clone(), self.update_callback.clone())
    }

    /// Connect to the messaging service
    #[wasm_bindgen]
    pub fn connect(&mut self) -> Promise {
        self.connection_state = ConnectionState::Connecting;

        // Notify connection state change
        if let Some(callback) = clone_shared_callback(&self.connection_callback) {
            if let Ok(state_value) = to_js_value(&self.connection_state) {
                let _ = callback.call1(&JsValue::NULL, &state_value);
            }
        }

        self.connection_state = ConnectionState::Connected;
        if let Some(callback) = clone_shared_callback(&self.connection_callback) {
            if let Ok(state_value) = to_js_value(&self.connection_state) {
                let _ = callback.call1(&JsValue::NULL, &state_value);
            }
        }

        let runtime_state = protocol_runtime_state();
        wasm_bindgen_futures::future_to_promise(async move {
            let has_runtime = {
                let guard = runtime_state.lock().await;
                guard.is_some()
            };
            if has_runtime {
                log_messaging_step("connect: protocol runtime already configured");
            } else {
                log_messaging_warn("connect: protocol runtime not configured yet");
            }
            Ok(JsValue::UNDEFINED)
        })
    }

    /// Disconnect from the messaging service
    #[wasm_bindgen]
    pub fn disconnect(&mut self) -> Promise {
        self.update_connection_state(ConnectionState::Disconnected);
        let instance_runtime_state = self.protocol_runtime.clone();
        let instance_sdk_api = self.protocol_sdk_api.clone();
        let configure_lock = protocol_runtime_configure_lock();
        wasm_bindgen_futures::future_to_promise(async move {
            let _configure_guard = configure_lock.lock().await;
            Self::detach_instance_runtime(&instance_runtime_state, &instance_sdk_api).await;
            Ok(JsValue::UNDEFINED)
        })
    }
}

impl MessagingClient {
    /// Installs the synchronized runtime and keeps it private until initial sync and storage are ready.
    async fn install_protocol_runtime(
        &self,
        state: ProtocolRuntimeState,
        envelope_v2_selected: bool,
    ) -> Result<(), JsValue> {
        let ProtocolRuntimeState {
            runtime,
            app_id,
            protocol_user_id,
            server_url,
            ..
        } = &state;
        let pts_total_limit_override = self
            .get_difference_pts_total_limit_override
            .lock()
            .ok()
            .and_then(|guard| *guard);
        let prepared = async {
            let api = create_protocol_runtime_sdk_api(
                runtime,
                *app_id,
                *protocol_user_id,
                server_url,
                pts_total_limit_override,
            )?;
            if envelope_v2_selected {
                api.trigger_updates_sync_once()
                    .await
                    .map_err(envelope_history::history_error)?;
            }
            #[cfg(target_arch = "wasm32")]
            let outbox = if envelope_v2_selected {
                let app = app_id.to_string();
                let namespace = ["host", server_url.as_str(), app.as_str()];
                Some(
                    mp_sdk_core::im::outbox::BrowserImOutbox::attach(
                        runtime,
                        *protocol_user_id,
                        &namespace,
                    )
                    .map_err(|error| to_js_sdk_error("StorageUnavailable", error.to_string()))?,
                )
            } else {
                None
            };
            api.register_update_listener(self.update_listener.clone())
                .map_err(map_core_error)?;
            #[cfg(target_arch = "wasm32")]
            {
                *self.wire2_outbox.lock().await = outbox;
            }
            Ok::<_, JsValue>(api)
        }
        .await;
        let api = match prepared {
            Ok(api) => api,
            Err(error) => {
                self.close_unpublished_runtime(runtime).await;
                return Err(error);
            }
        };
        let global = protocol_runtime_state();
        let mut guard = global.lock().await;
        *guard = Some(state.clone());
        set_protocol_runtime_sdk_api(Some(api.clone()));
        *self.protocol_runtime.lock().await = Some(state);
        *self.protocol_sdk_api.lock().await = Some(api);
        log_messaging_step("configure_protocol_runtime: ready");
        Ok(())
    }

    /// Stops a newly opened channel if its application state cannot be initialized.
    async fn close_unpublished_runtime(&self, runtime: &ProtocolClientRuntime) {
        if let Err(error) = runtime.disconnect().await {
            tracing::debug!(%error, "failed to close unpublished Web IM runtime");
        }
    }

    /// Updates the local state and reports it to the optional JavaScript listener.
    fn update_connection_state(&mut self, state: ConnectionState) {
        self.connection_state = state;
        if let Some(callback) = clone_shared_callback(&self.connection_callback) {
            if let Ok(state_value) = to_js_value(&self.connection_state) {
                let _ = callback.call1(&JsValue::NULL, &state_value);
            }
        }
    }

    /// Closes one instance under the configuration lock and clears its own compatibility runtime.
    async fn detach_instance_runtime(
        instance_runtime: &Mutex<Option<ProtocolRuntimeState>>,
        instance_api: &ProtocolSdkApi,
    ) {
        let api = instance_api.lock().await.take();
        let previous = instance_runtime.lock().await.take();
        let owns_global = api.as_ref().is_some_and(|api| {
            PROTOCOL_RUNTIME_SDK_API.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .is_some_and(|global| Rc::ptr_eq(global, api))
            })
        });
        if owns_global {
            protocol_runtime_state().lock().await.take();
            set_protocol_runtime_sdk_api(None);
        }
        if let Some(state) = previous {
            if let Err(error) = state.runtime.disconnect().await {
                tracing::debug!(app_id = state.app_id, %error, "browser Wire2 runtime close completed with an error");
            }
        }
    }

    pub(crate) fn duplicate(&self) -> Self {
        Self {
            api_endpoint: self.api_endpoint.clone(),
            connection_state: self.connection_state.clone(),
            message_callback: self.message_callback.clone(),
            connection_callback: self.connection_callback.clone(),
            update_callback: self.update_callback.clone(),
            update_listener: self.update_listener.clone(),
            get_difference_pts_total_limit_override: self
                .get_difference_pts_total_limit_override
                .clone(),
            protocol_runtime: self.protocol_runtime.clone(),
            protocol_sdk_api: self.protocol_sdk_api.clone(),
            #[cfg(target_arch = "wasm32")]
            wire2_outbox: self.wire2_outbox.clone(),
        }
    }
}

async fn load_wasm_message_history_from_core(
    sdk_api: Rc<mp_sdk_core::sdk_api::SdkApi>,
    runtime_for_difference: Option<(ProtocolClientRuntime, i64, i64, String)>,
    protocol_user_id: i64,
    peer_user_id: i64,
    before_message_id: i64,
    limit: u32,
) -> Result<JsValue, JsValue> {
    sdk_api
        .ensure_dialog_holes_initialized(CORE_PEER_TYPE_USER, peer_user_id, before_message_id)
        .await
        .map_err(map_core_error)?;

    if let Some((runtime, _, _, _)) = runtime_for_difference.as_ref() {
        preflight_wasm_private_e2ee_runtime_difference(runtime, protocol_user_id).await?;
    }

    sdk_api
        .trigger_updates_sync_once()
        .await
        .map_err(map_core_error)?;
    log_messaging_step("get_message_history: core difference sync complete");

    if let Some((runtime, app_id, _, server_url)) = runtime_for_difference.as_ref() {
        persist_runtime_updates_state(runtime, server_url.as_str(), *app_id, protocol_user_id);
    }

    let local_messages = read_wasm_message_history_from_local_core(
        sdk_api.as_ref(),
        protocol_user_id,
        peer_user_id,
        limit,
    )
    .await?;
    let local_messages = if local_messages.is_empty() {
        sdk_api
            .get_messages_backward(
                CORE_PEER_TYPE_USER,
                peer_user_id,
                before_message_id,
                usize::try_from(limit).unwrap_or(usize::MAX),
            )
            .await
            .map_err(map_core_error)?
    } else {
        local_messages
    };
    serialize_wasm_message_history(local_messages, protocol_user_id, peer_user_id)
}

async fn read_wasm_message_history_from_local_core(
    sdk_api: &mp_sdk_core::sdk_api::SdkApi,
    _protocol_user_id: i64,
    peer_user_id: i64,
    limit: u32,
) -> Result<Vec<LocalMessage>, JsValue> {
    sdk_api
        .get_local_messages_backward(
            CORE_PEER_TYPE_USER,
            peer_user_id,
            i64::MAX,
            usize::try_from(limit).unwrap_or(usize::MAX),
        )
        .await
        .map_err(map_core_error)
}

fn serialize_wasm_message_history(
    local_messages: Vec<LocalMessage>,
    protocol_user_id: i64,
    peer_user_id: i64,
) -> Result<JsValue, JsValue> {
    let messages = local_messages
        .into_iter()
        .map(|message| local_message_to_wasm_message(message, protocol_user_id))
        .collect::<Vec<_>>();
    log_messaging_step(&format!(
        "get_message_history: loaded via core hole-aware api peer_user={} count={}",
        peer_user_id,
        messages.len()
    ));
    to_js_value(&messages).map_err(|error| {
        to_js_sdk_error(
            "SerializationError",
            format!("failed to serialize message history: {}", error),
        )
    })
}

fn clone_shared_callback(
    callback: &Arc<std::sync::Mutex<Option<js_sys::Function>>>,
) -> Option<js_sys::Function> {
    callback.lock().ok().and_then(|guard| guard.clone())
}

fn replace_shared_callback(
    slot: &Arc<std::sync::Mutex<Option<js_sys::Function>>>,
    callback: Option<js_sys::Function>,
) {
    if let Ok(mut guard) = slot.lock() {
        *guard = callback;
    }
}
