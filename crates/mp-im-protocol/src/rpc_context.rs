//! RPC Context Module
//!
//! This module provides the RpcContext structure that contains complete context
//! information for RPC handlers, including connection, session, device, user,
//! and request metadata.
//!
//! # Requirements
//! - 4.1: Provide connection_id in RpcContext
//! - 4.2: Provide session_id in RpcContext
//! - 4.3: Provide device_id in RpcContext
//! - 4.4: Provide user_id (if authenticated) in RpcContext
//! - 4.5: Provide request metadata (timestamp, method_id) in RpcContext

#[cfg(feature = "server")]
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[cfg(feature = "server")]
use crate::error::{ProtocolError, ProtocolResult};
use crate::time::{SystemTime, UNIX_EPOCH};

/// Shared by requests on one concrete transport connection.
#[cfg(feature = "server")]
#[derive(Debug, Clone, Default)]
pub(crate) struct EnvelopeConnectionSync(Arc<EnvelopeConnectionSyncState>);

#[cfg(feature = "server")]
#[derive(Debug, Default)]
struct EnvelopeConnectionSyncState {
    difference_running: AtomicBool,
    push_gate_open: AtomicBool,
}

#[cfg(feature = "server")]
impl PartialEq for EnvelopeConnectionSync {
    /// Compares identity independently of whether a request is running.
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(feature = "server")]
impl EnvelopeConnectionSync {
    /// Reports whether synchronization has made this link eligible for live updates.
    pub(crate) fn push_gate_open(&self) -> bool {
        self.0.push_gate_open.load(Ordering::Acquire)
    }

    /// Enables live updates for this link while keeping the delivery cursor independent.
    pub(crate) fn open_push_gate(&self) {
        self.0.push_gate_open.store(true, Ordering::Release);
    }
}

/// Holds the current connection's v2 difference slot until the handler exits.
#[cfg(feature = "server")]
#[must_use]
pub struct EnvelopeDifferenceGuard<'a>(&'a AtomicBool);

#[cfg(feature = "server")]
impl Drop for EnvelopeDifferenceGuard<'_> {
    /// Releases the slot on success, error, or unwind.
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// RPC Context containing complete information about an RPC call.
///
/// This structure provides all necessary context to RPC handlers, including:
/// - Connection information (connection_id)
/// - Session information (session_id)
/// - Device information (device_id)
/// - User information (user_id, if authenticated)
/// - App information (app_id, if provided by session context)
/// - Request metadata (request_id, method_id, timestamp)
///
/// # Example
/// ```
/// use mp_im_protocol::RpcContext;
///
/// let context = RpcContext::builder()
///     .connection_id("conn-123".to_string())
///     .session_id(456)
///     .device_id(789)
///     .user_id(Some(1001))
///     .app_id(Some(500))
///     .request_id(1)
///     .method_id(2001)
///     .build();
///
/// assert_eq!(context.connection_id(), "conn-123");
/// assert_eq!(context.device_id(), 789);
/// assert_eq!(context.user_id(), Some(1001));
/// assert_eq!(context.app_id(), Some(500));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct RpcContext {
    /// Unique identifier for the connection
    connection_id: String,

    /// Session identifier
    session_id: i64,

    /// Device identifier
    device_id: i64,

    /// User identifier (None if not authenticated)
    user_id: Option<i64>,

    /// App identifier (None if not provided by session context)
    app_id: Option<i64>,

    /// Server-issued authorization session id (JWT JTI), if the connection was authenticated.
    auth_session_id: Option<String>,
    #[cfg(feature = "server")]
    platform_session: Option<PlatformRpcSession>,

    /// Server-verified tenant UUID associated with the authorization session.
    tenant_id: Option<String>,

    /// Message envelope v2 selected for the authenticated transport connection.
    message_envelope_v2: bool,

    /// Current connection's highest delivered device inbox position.
    delivered_inbox_qts: Option<i64>,

    /// Shared synchronization state for this authenticated, negotiated connection.
    #[cfg(feature = "server")]
    envelope_connection_sync: Option<EnvelopeConnectionSync>,

    /// Request identifier
    request_id: i64,

    /// Method identifier
    method_id: i32,

    /// Unix timestamp when the context was created
    timestamp: i64,
}

/// Current platform authorization verified by the Wire2 channel.
#[cfg(feature = "server")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformRpcSession {
    /// Authorization reference from the current credential, including after in-channel rotation.
    pub authorization_id: uuid::Uuid,
    /// Separately verified device session when the authorization is an OAuth access token.
    pub device_session_id: Option<uuid::Uuid>,
    /// Expiry of the current Wire2 credential, in Unix microseconds.
    pub expires_at_us: i64,
}

impl RpcContext {
    /// Whether this authenticated connection negotiated message envelope v2.
    pub fn message_envelope_v2(&self) -> bool {
        self.message_envelope_v2
    }

    /// Highest inbox position delivered on this authenticated main connection.
    pub fn delivered_inbox_qts(&self) -> Option<i64> {
        self.delivered_inbox_qts
    }

    /// Whether this authenticated v2 connection has opened its sync gate.
    #[cfg(feature = "server")]
    pub fn envelope_sync_gate_open(&self) -> bool {
        self.envelope_connection_sync
            .as_ref()
            .is_some_and(EnvelopeConnectionSync::push_gate_open)
    }

    /// Reserves this link's exclusive envelope difference slot without waiting.
    #[cfg(feature = "server")]
    pub fn begin_envelope_difference(&self) -> ProtocolResult<EnvelopeDifferenceGuard<'_>> {
        let running = &self.verified_envelope_sync()?.0.difference_running;
        running
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .map_err(|_| ProtocolError::RpcError {
                code: 409,
                message: "SYNC_DIFFERENCE_IN_PROGRESS".to_owned(),
            })?;
        Ok(EnvelopeDifferenceGuard(running))
    }

    /// Opens live delivery before an authenticated sync reads its cursor snapshot.
    #[cfg(feature = "server")]
    pub fn open_envelope_sync_gate(&self) -> ProtocolResult<()> {
        self.verified_envelope_sync()?.open_push_gate();
        Ok(())
    }

    /// Returns the shared state from the verified transport binding.
    #[cfg(feature = "server")]
    fn verified_envelope_sync(&self) -> ProtocolResult<&EnvelopeConnectionSync> {
        self.envelope_connection_sync
            .as_ref()
            .ok_or_else(|| ProtocolError::RpcError {
                code: 401,
                message: "IM_ENVELOPE_SYNC_SCOPE_INVALID".to_owned(),
            })
    }

    /// Creates a new RpcContextBuilder for constructing an RpcContext.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::RpcContext;
    ///
    /// let context = RpcContext::builder()
    ///     .connection_id("conn-1".to_string())
    ///     .session_id(100)
    ///     .device_id(200)
    ///     .request_id(1)
    ///     .method_id(1001)
    ///     .build();
    /// ```
    pub fn builder() -> RpcContextBuilder {
        RpcContextBuilder::new()
    }

    /// Returns the connection identifier.
    pub fn connection_id(&self) -> &str {
        &self.connection_id
    }

    /// Returns the session identifier.
    pub fn session_id(&self) -> i64 {
        self.session_id
    }

    /// Returns the device identifier.
    pub fn device_id(&self) -> i64 {
        self.device_id
    }

    /// Returns the user identifier (None if not authenticated).
    pub fn user_id(&self) -> Option<i64> {
        self.user_id
    }

    /// Returns the app identifier (None if not provided by session context).
    pub fn app_id(&self) -> Option<i64> {
        self.app_id
    }

    /// Returns the server-issued authorization session id, when bound by the gateway.
    pub fn auth_session_id(&self) -> Option<&str> {
        self.auth_session_id.as_deref()
    }

    /// Returns the platform authority bound to this request by the Wire2 dispatcher.
    #[cfg(feature = "server")]
    pub fn platform_session(&self) -> Option<&PlatformRpcSession> {
        self.platform_session.as_ref()
    }

    /// Returns the tenant UUID bound by the authenticated gateway connection.
    pub fn tenant_id(&self) -> Option<&str> {
        self.tenant_id.as_deref()
    }

    /// Returns the request identifier.
    pub fn request_id(&self) -> i64 {
        self.request_id
    }

    /// Returns the method identifier.
    pub fn method_id(&self) -> i32 {
        self.method_id
    }

    /// Returns the Unix timestamp when the context was created.
    pub fn timestamp(&self) -> i64 {
        self.timestamp
    }

    /// Returns true if the context represents an authenticated user.
    pub fn is_authenticated(&self) -> bool {
        self.user_id.is_some()
    }
}

/// Builder for constructing RpcContext instances.
///
/// This builder implements the builder pattern to allow flexible and
/// readable construction of RpcContext objects.
///
/// # Example
/// ```
/// use mp_im_protocol::RpcContext;
///
/// let context = RpcContext::builder()
///     .connection_id("conn-abc".to_string())
///     .session_id(123)
///     .device_id(456)
///     .user_id(Some(789))
///     .app_id(Some(500))
///     .request_id(1)
///     .method_id(2001)
///     .timestamp(1234567890)
///     .build();
/// ```
#[derive(Debug, Default)]
pub struct RpcContextBuilder {
    connection_id: Option<String>,
    session_id: Option<i64>,
    device_id: Option<i64>,
    user_id: Option<i64>,
    app_id: Option<i64>,
    auth_session_id: Option<String>,
    #[cfg(feature = "server")]
    platform_session: Option<PlatformRpcSession>,
    tenant_id: Option<String>,
    message_envelope_v2: bool,
    delivered_inbox_qts: Option<i64>,
    #[cfg(feature = "server")]
    envelope_connection_sync: Option<EnvelopeConnectionSync>,
    request_id: Option<i64>,
    method_id: Option<i32>,
    timestamp: Option<i64>,
}

impl RpcContextBuilder {
    /// Creates a new RpcContextBuilder with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the message envelope capability verified by connection registration.
    #[cfg(feature = "server")]
    pub(crate) fn message_envelope_v2(mut self, negotiated: bool) -> Self {
        self.message_envelope_v2 = negotiated;
        self
    }

    /// Copies the delivery position from the current bound connection.
    #[cfg(feature = "server")]
    pub(crate) fn delivered_inbox_qts(mut self, qts: Option<i64>) -> Self {
        self.delivered_inbox_qts = qts;
        self
    }

    /// Attaches the synchronization state of the verified transport connection.
    #[cfg(feature = "server")]
    pub(crate) fn envelope_connection_sync(mut self, sync: Option<EnvelopeConnectionSync>) -> Self {
        self.envelope_connection_sync = sync;
        self
    }

    /// Sets the connection identifier.
    pub fn connection_id(mut self, connection_id: String) -> Self {
        self.connection_id = Some(connection_id);
        self
    }

    /// Sets the session identifier.
    pub fn session_id(mut self, session_id: i64) -> Self {
        self.session_id = Some(session_id);
        self
    }

    /// Sets the device identifier.
    pub fn device_id(mut self, device_id: i64) -> Self {
        self.device_id = Some(device_id);
        self
    }

    /// Sets the user identifier (None for unauthenticated requests).
    pub fn user_id(mut self, user_id: Option<i64>) -> Self {
        self.user_id = user_id;
        self
    }

    /// Sets the app identifier (None for default app scope).
    pub fn app_id(mut self, app_id: Option<i64>) -> Self {
        self.app_id = app_id;
        self
    }

    /// Sets the server-verified authorization session id for this connection.
    pub fn auth_session_id(mut self, auth_session_id: Option<String>) -> Self {
        self.auth_session_id = auth_session_id;
        self
    }

    /// Sets the server-verified tenant UUID for this authenticated connection.
    pub fn tenant_id(mut self, tenant_id: Option<String>) -> Self {
        self.tenant_id = tenant_id;
        self
    }

    /// Sets the current platform session from the verified channel, outside the request payload.
    #[cfg(feature = "server")]
    pub(crate) fn platform_session(mut self, session: Option<PlatformRpcSession>) -> Self {
        self.platform_session = session;
        self
    }

    /// Sets the request identifier.
    pub fn request_id(mut self, request_id: i64) -> Self {
        self.request_id = Some(request_id);
        self
    }

    /// Sets the method identifier.
    pub fn method_id(mut self, method_id: i32) -> Self {
        self.method_id = Some(method_id);
        self
    }

    /// Sets the timestamp (Unix timestamp in seconds).
    /// If not set, the current time will be used when building.
    pub fn timestamp(mut self, timestamp: i64) -> Self {
        self.timestamp = Some(timestamp);
        self
    }

    /// Builds the RpcContext.
    ///
    /// # Panics
    /// Panics if any required field is not set:
    /// - connection_id
    /// - session_id
    /// - device_id
    /// - request_id
    /// - method_id
    ///
    /// The timestamp will default to the current time if not set.
    /// The user_id defaults to None if not set.
    pub fn build(self) -> RpcContext {
        let timestamp = self.timestamp.unwrap_or_else(|| {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64
        });

        RpcContext {
            connection_id: self.connection_id.expect("connection_id is required"),
            session_id: self.session_id.expect("session_id is required"),
            device_id: self.device_id.expect("device_id is required"),
            user_id: self.user_id,
            app_id: self.app_id,
            auth_session_id: self.auth_session_id,
            #[cfg(feature = "server")]
            platform_session: self.platform_session,
            tenant_id: self.tenant_id,
            message_envelope_v2: self.message_envelope_v2,
            delivered_inbox_qts: self.delivered_inbox_qts,
            #[cfg(feature = "server")]
            envelope_connection_sync: self.envelope_connection_sync,
            request_id: self.request_id.expect("request_id is required"),
            method_id: self.method_id.expect("method_id is required"),
            timestamp,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rpc_context_builder_complete() {
        let context = RpcContext::builder()
            .connection_id("conn-123".to_string())
            .session_id(456)
            .device_id(789)
            .user_id(Some(1001))
            .app_id(Some(500))
            .auth_session_id(Some("session-jti".to_string()))
            .tenant_id(Some("00000000-0000-0000-0000-000000000001".to_string()))
            .request_id(1)
            .method_id(2001)
            .timestamp(1234567890)
            .build();

        assert_eq!(context.connection_id(), "conn-123");
        assert_eq!(context.session_id(), 456);
        assert_eq!(context.device_id(), 789);
        assert_eq!(context.user_id(), Some(1001));
        assert_eq!(context.app_id(), Some(500));
        assert_eq!(context.auth_session_id(), Some("session-jti"));
        assert_eq!(
            context.tenant_id(),
            Some("00000000-0000-0000-0000-000000000001")
        );
        assert_eq!(context.request_id(), 1);
        assert_eq!(context.method_id(), 2001);
        assert_eq!(context.timestamp(), 1234567890);
        assert!(context.is_authenticated());
    }

    #[test]
    fn test_rpc_context_builder_unauthenticated() {
        let context = RpcContext::builder()
            .connection_id("conn-456".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None)
            .app_id(None)
            .request_id(2)
            .method_id(3001)
            .build();

        assert_eq!(context.user_id(), None);
        assert_eq!(context.app_id(), None);
        assert_eq!(context.auth_session_id(), None);
        assert_eq!(context.tenant_id(), None);
        assert!(!context.is_authenticated());
    }

    #[test]
    fn test_rpc_context_builder_auto_timestamp() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        let context = RpcContext::builder()
            .connection_id("conn-789".to_string())
            .session_id(300)
            .device_id(400)
            .request_id(3)
            .method_id(4001)
            .build();

        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;

        assert!(context.timestamp() >= before);
        assert!(context.timestamp() <= after);
    }

    #[test]
    #[should_panic(expected = "connection_id is required")]
    fn test_rpc_context_builder_missing_connection_id() {
        RpcContext::builder()
            .session_id(100)
            .device_id(200)
            .request_id(1)
            .method_id(1001)
            .build();
    }

    #[test]
    #[should_panic(expected = "session_id is required")]
    fn test_rpc_context_builder_missing_session_id() {
        RpcContext::builder()
            .connection_id("conn-1".to_string())
            .device_id(200)
            .request_id(1)
            .method_id(1001)
            .build();
    }

    #[test]
    #[should_panic(expected = "device_id is required")]
    fn test_rpc_context_builder_missing_device_id() {
        RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .request_id(1)
            .method_id(1001)
            .build();
    }

    #[test]
    #[should_panic(expected = "request_id is required")]
    fn test_rpc_context_builder_missing_request_id() {
        RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .method_id(1001)
            .build();
    }

    #[test]
    #[should_panic(expected = "method_id is required")]
    fn test_rpc_context_builder_missing_method_id() {
        RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .request_id(1)
            .build();
    }

    #[test]
    fn test_rpc_context_clone() {
        let context1 = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .request_id(1)
            .method_id(1001)
            .build();

        let context2 = context1.clone();

        assert_eq!(context1, context2);
        assert_eq!(context1.connection_id(), context2.connection_id());
        assert_eq!(context1.device_id(), context2.device_id());
    }

    #[test]
    fn test_rpc_context_debug() {
        let context = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .request_id(1)
            .method_id(1001)
            .build();

        let debug_str = format!("{:?}", context);
        assert!(debug_str.contains("conn-1"));
        assert!(debug_str.contains("100"));
        assert!(debug_str.contains("200"));
    }
}
