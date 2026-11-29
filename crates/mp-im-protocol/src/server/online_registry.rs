//! Online Device Registry Module
//!
//! This module provides the OnlineDeviceRegistry that combines DeviceRegistry
//! and UserRegistry to maintain bidirectional mappings between users and devices.
//!
//! # Requirements
//! - 13.1: Maintain bidirectional mapping in OnlineDeviceRegistry
//! - 13.2: Register device after handshake with user_id = None
//! - 13.3: Update DeviceContext with user_id after login
//! - 13.6: Remove device from registry on disconnect
//! - 13.7: Support configurable max devices per user
//! - 13.8: Disconnect oldest device when max limit reached

use crate::lock::RwLock;
use crate::rpc_context::EnvelopeConnectionSync;
use crate::server::{
    ConnectionRole, DeviceContext, DeviceRegistry, SharedConnection, UserRegistry,
};
use crate::time::Instant;
use crate::wire2::resume::ResumeGate;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

const INBOX_UNDELIVERED: i64 = -1;

/// Configuration for OnlineDeviceRegistry.
#[derive(Debug, Clone, Default)]
pub struct OnlineRegistryConfig {
    /// Maximum number of concurrent devices per user.
    /// None means unlimited devices.
    pub max_devices_per_user: Option<usize>,
}

/// Online Device Registry combining DeviceRegistry and UserRegistry.
///
/// This registry maintains bidirectional mappings:
/// - device_id → DeviceContext (via DeviceRegistry)
/// - user_id → Set<device_id> (via UserRegistry)
///
/// It provides O(1) lookups in both directions and enforces max devices per user.
///
/// # Thread Safety
/// This structure is thread-safe and can be shared across multiple threads
/// using Arc<OnlineDeviceRegistry>.
///
/// # Example
/// ```
/// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig, DeviceContext};
/// use std::sync::Arc;
///
/// let config = OnlineRegistryConfig::default();
/// let registry = OnlineDeviceRegistry::new(config);
///
/// // Note: In real usage, you would provide an actual Connection implementation
/// ```
pub struct OnlineDeviceRegistry {
    device_registry: Arc<DeviceRegistry>,
    user_registry: Arc<UserRegistry>,
    connection_contexts: RwLock<HashMap<String, ConnectionContext>>,
    user_connections: RwLock<HashMap<i64, HashSet<String>>>,
    device_connections: RwLock<HashMap<i64, HashSet<String>>>,
    config: OnlineRegistryConfig,
}

/// Online state for a single transport connection.
#[derive(Clone)]
pub struct ConnectionContext {
    pub connection_id: String,
    pub device_id: i64,
    pub user_id: Option<i64>,
    pub app_id: Option<i64>,
    /// Server-verified JWT authorization session id. This is connection scoped
    /// because one device can have multiple independently authenticated links.
    pub auth_session_id: Option<String>,
    /// Server-verified tenant UUID from the same signed authorization session.
    pub tenant_id: Option<String>,
    pub node_id: Option<String>,
    pub session_id: i64,
    pub role: ConnectionRole,
    pub connection: SharedConnection,
    pub connected_at: Instant,
    pub last_activity: Instant,
    negotiated_message_envelope_v2: bool,
    delivered_inbox_qts: Arc<AtomicI64>,
    envelope_connection_sync: EnvelopeConnectionSync,
}

/// Copyable connection metadata for local routing and future cluster indexes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionMetadata {
    pub connection_id: String,
    pub device_id: i64,
    pub user_id: Option<i64>,
    pub app_id: Option<i64>,
    pub node_id: Option<String>,
    pub session_id: i64,
    pub role: ConnectionRole,
    pub connected_at: Instant,
    pub last_seen: Instant,
}

impl ConnectionContext {
    pub fn from_device_context(
        connection_id: String,
        session_id: i64,
        role: ConnectionRole,
        context: &DeviceContext,
    ) -> Self {
        Self {
            connection_id,
            device_id: context.device_id,
            user_id: context.user_id,
            app_id: context.app_id,
            auth_session_id: None,
            tenant_id: None,
            node_id: local_connection_node_id(),
            session_id,
            role,
            connection: Arc::clone(&context.connection),
            connected_at: context.connected_at,
            last_activity: context.last_activity,
            negotiated_message_envelope_v2: false,
            delivered_inbox_qts: Arc::new(AtomicI64::new(INBOX_UNDELIVERED)),
            envelope_connection_sync: EnvelopeConnectionSync::default(),
        }
    }

    /// Exposes the handshake capability after this connection has a verified binding.
    pub fn message_envelope_v2(&self) -> bool {
        self.negotiated_message_envelope_v2
            && self.auth_session_id.is_some()
            && self.tenant_id.is_some()
    }

    /// Shares this connection's sync state only after authenticated v2 negotiation.
    pub(super) fn envelope_connection_sync(&self) -> Option<EnvelopeConnectionSync> {
        self.message_envelope_v2()
            .then(|| self.envelope_connection_sync.clone())
    }

    /// Checks whether this connection can receive newly produced business updates.
    pub fn accepts_updates(&self) -> bool {
        self.role.accepts_updates()
            && (!self.negotiated_message_envelope_v2
                || self.envelope_connection_sync.push_gate_open())
    }

    /// Captures the detached v2 role and push permission without copying delivery positions.
    pub fn resume_gate(&self) -> ResumeGate {
        match self.role {
            ConnectionRole::FileTransferOnly => ResumeGate::FileTransferOnly,
            ConnectionRole::Normal
                if self.message_envelope_v2() && self.envelope_connection_sync.push_gate_open() =>
            {
                ResumeGate::Synchronized
            }
            _ => ResumeGate::Pending,
        }
    }

    /// Returns the highest device inbox position delivered on this connection.
    pub fn delivered_inbox_qts(&self) -> Option<i64> {
        if !self.tracks_inbox_delivery() {
            return None;
        }
        let delivered = self.delivered_inbox_qts.load(Ordering::Acquire);
        (delivered >= 0).then_some(delivered)
    }

    /// Sets the initial inbox position from first sync if the connection has no position yet.
    pub fn initialize_inbox_delivery(&self, qts: i64) -> bool {
        qts >= 0
            && self.tracks_inbox_delivery()
            && self
                .delivered_inbox_qts
                .compare_exchange(INBOX_UNDELIVERED, qts, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
    }

    /// Advances the position when an inbox or difference response reaches this connection.
    pub fn advance_inbox_delivery(&self, qts: i64) -> bool {
        qts >= 0
            && self.tracks_inbox_delivery()
            && self.delivered_inbox_qts.fetch_max(qts, Ordering::AcqRel) < qts
    }

    /// Initializes or advances the inbox position after a successful wire2 response is enqueued.
    pub fn record_enqueued_inbox_response(
        &self,
        request: &crate::protocol::ApiRequest,
        response: &crate::protocol::ApiResponse,
    ) -> bool {
        use crate::protocol::{
            api_response, ApiMethodId, MessagesGetInboxResponse, UpdatesGetDifferenceRequest,
            UpdatesGetDifferenceResponse, UpdatesGetStateResponse,
        };
        use prost::Message;

        if !response.success
            || response.request_id != request.request_id
            || self.app_id != Some(response.app_id)
            || (request.app_id != 0 && request.app_id != response.app_id)
            || !self.tracks_inbox_delivery()
        {
            return false;
        }
        let Some(api_response::Result::Data(data)) = &response.result else {
            return false;
        };
        match ApiMethodId::try_from(request.method_id) {
            Ok(ApiMethodId::ApiUpdatesGetstate) => UpdatesGetStateResponse::decode(data.as_slice())
                .ok()
                .filter(|state| state.result.is_some())
                .and_then(|state| state.sync_state)
                .is_some_and(|state| self.initialize_inbox_delivery(state.qts)),
            Ok(ApiMethodId::ApiUpdatesGetdifference)
                if self.message_envelope_v2()
                    && UpdatesGetDifferenceRequest::decode(request.params.as_slice())
                        .is_ok_and(|request| request.from_state.is_some()) =>
            {
                UpdatesGetDifferenceResponse::decode(data.as_slice())
                    .ok()
                    .filter(|page| {
                        page.result
                            .as_ref()
                            .is_some_and(|result| result.kind.is_some())
                    })
                    .and_then(|page| page.sync_state)
                    .is_some_and(|state| self.advance_inbox_delivery(state.qts))
            }
            Ok(ApiMethodId::ApiMessagesGetInbox) => {
                MessagesGetInboxResponse::decode(data.as_slice())
                    .ok()
                    .filter(|page| page.covered_qts <= page.head_qts)
                    .is_some_and(|page| self.advance_inbox_delivery(page.covered_qts))
            }
            _ => false,
        }
    }

    /// Only authenticated main connections participate in device inbox delivery.
    fn tracks_inbox_delivery(&self) -> bool {
        self.role.accepts_updates() && self.auth_session_id.is_some() && self.tenant_id.is_some()
    }
}

fn local_connection_node_id() -> Option<String> {
    super::configured_cluster_node_label().or_else(|| Some("local".to_string()))
}

impl OnlineDeviceRegistry {
    /// Creates a new OnlineDeviceRegistry with the given configuration.
    ///
    /// # Arguments
    /// * `config` - Configuration including max devices per user
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let config = OnlineRegistryConfig {
    ///     max_devices_per_user: Some(5),
    /// };
    /// let registry = OnlineDeviceRegistry::new(config);
    /// ```
    pub fn new(config: OnlineRegistryConfig) -> Self {
        Self {
            device_registry: Arc::new(DeviceRegistry::new()),
            user_registry: Arc::new(UserRegistry::new()),
            connection_contexts: RwLock::new(HashMap::new()),
            user_connections: RwLock::new(HashMap::new()),
            device_connections: RwLock::new(HashMap::new()),
            config,
        }
    }

    /// Registers a device after handshake completion.
    ///
    /// The device is registered with user_id = None. The user_id will be set
    /// later when the user logs in via `update_user_id()`.
    ///
    /// # Arguments
    /// * `context` - The DeviceContext to register
    ///
    /// # Requirements
    /// Validates: Requirements 13.2
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig, DeviceContext};
    /// use std::sync::Arc;
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    ///
    /// // Note: In real usage, you would provide an actual Connection implementation
    /// ```
    pub fn register_device(&self, context: DeviceContext) {
        self.register_device_with_envelope_negotiation(context, false);
    }

    /// Registers a concrete transport together with the capability selected by its handshake.
    pub(super) fn register_device_with_envelope_negotiation(
        &self,
        context: DeviceContext,
        message_envelope_v2: bool,
    ) {
        let mut connection = ConnectionContext::from_device_context(
            context.connection_id.clone(),
            0,
            ConnectionRole::Pending,
            &context,
        );
        connection.negotiated_message_envelope_v2 = message_envelope_v2;
        let mut contexts = self.connection_contexts.write();
        self.replace_connection_context(&mut contexts, connection);
        let previous_user = self
            .device_registry
            .get_device_context(context.device_id)
            .and_then(|device| device.user_id);
        if let Some(user_id) = previous_user.filter(|user| Some(*user) != context.user_id) {
            self.user_registry
                .remove_user_device(user_id, context.device_id);
        }
        if let Some(user_id) = context.user_id {
            self.user_registry
                .add_user_device(user_id, context.device_id);
        }
        self.device_registry.register_device(context);
    }

    /// Registers a connection-level context without replacing other same-device connections.
    pub fn register_connection_context(&self, context: ConnectionContext) {
        self.replace_connection_context(&mut self.connection_contexts.write(), context);
    }

    /// Updates both indexes under the connection write lock, including a Wire2 device ID change.
    fn replace_connection_context(
        &self,
        contexts: &mut HashMap<String, ConnectionContext>,
        context: ConnectionContext,
    ) {
        let previous = contexts.insert(context.connection_id.clone(), context.clone());
        if let Some(previous) = &previous {
            self.remove_connection_indexes(previous);
        }
        self.add_connection_indexes(&context);
        if let Some(previous) = previous {
            self.refresh_device_context(contexts, &previous);
        }
    }

    /// Promotes a surviving connection for the same device or removes the unused device entry.
    fn refresh_device_context(
        &self,
        contexts: &HashMap<String, ConnectionContext>,
        removed: &ConnectionContext,
    ) {
        let Some(mut device) = self.device_registry.get_device_context(removed.device_id) else {
            return;
        };
        if device.connection_id != removed.connection_id {
            return;
        }
        let siblings = self.device_connections.read();
        let replacement = siblings
            .get(&removed.device_id)
            .into_iter()
            .flatten()
            .filter_map(|id| contexts.get(id))
            .max_by(|left, right| {
                left.connected_at
                    .cmp(&right.connected_at)
                    .then_with(|| left.connection_id.cmp(&right.connection_id))
            });
        if let Some(connection) = replacement {
            // A platform authorization belongs to its connection, even when that connection
            // becomes the device's outbound sink. Keep the existing legacy ownership.
            device.connection_id.clone_from(&connection.connection_id);
            device.connection = Arc::clone(&connection.connection);
            device.connected_at = connection.connected_at;
            device.last_activity = connection.last_activity;
            self.device_registry.register_device(device);
        } else {
            self.remove_device_context(removed.device_id);
        }
    }

    /// Removes the legacy device entry together with its device-level user membership.
    fn remove_device_context(&self, device_id: i64) -> Option<DeviceContext> {
        let device = self.device_registry.remove_device(device_id)?;
        if let Some(user_id) = device.user_id {
            self.user_registry.remove_user_device(user_id, device_id);
        }
        Some(device)
    }

    /// Updates the user_id for a device after successful login.
    ///
    /// This method:
    /// 1. Updates the DeviceContext with the user_id
    /// 2. Adds the device to the user's device set in UserRegistry
    /// 3. Enforces max devices per user limit if configured
    /// 4. Disconnects the oldest device if limit is exceeded
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `user_id` - The user identifier to associate with the device
    ///
    /// # Returns
    /// - `Ok(None)` if the device was updated successfully
    /// - `Ok(Some(disconnected_device_id))` if a device was disconnected due to max limit
    /// - `Err(())` if the device was not found
    ///
    /// # Requirements
    /// Validates: Requirements 13.3, 13.8
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    ///
    /// // After device is registered and user logs in:
    /// // let result = registry.update_user_id(device_id, user_id);
    /// ```
    // Public registry API returns Err(()) for "not found"; changing the error type is an API change.
    #[allow(clippy::result_unit_err)]
    pub fn update_user_id(&self, device_id: i64, user_id: i64) -> Result<Option<i64>, ()> {
        let mut contexts = self.connection_contexts.write();
        let previous = self
            .device_registry
            .get_device_context(device_id)
            .ok_or(())?;
        if !self.device_registry.update_user_id(device_id, user_id) {
            return Err(());
        }
        if let Some(previous_user_id) = previous.user_id.filter(|&old| old != user_id) {
            self.user_registry
                .remove_user_device(previous_user_id, device_id);
        }
        self.update_connection_user_id_for_device(&mut contexts, device_id, user_id);

        // Check if we need to enforce max devices limit
        let mut disconnected_device_id = None;

        if let Some(max_devices) = self.config.max_devices_per_user {
            let current_device_count = self.user_registry.device_count_for_user(user_id);

            if current_device_count >= max_devices {
                // Find the oldest device to disconnect
                if let Some(oldest_device_id) = self.find_oldest_device_for_user(user_id) {
                    // Don't disconnect the device we're currently adding
                    if oldest_device_id != device_id {
                        self.disconnect_device_with_contexts(&mut contexts, oldest_device_id);
                        disconnected_device_id = Some(oldest_device_id);
                    }
                }
            }
        }

        // Add the device to the user's device set
        self.user_registry.add_user_device(user_id, device_id);

        Ok(disconnected_device_id)
    }

    /// Updates the app_id for a device after app/session binding.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier
    /// * `app_id` - The app identifier to associate with the device
    ///
    /// # Returns
    /// - `Ok(())` if the device was updated successfully
    /// - `Err(())` if the device was not found
    // Public registry API returns Err(()) for "not found"; changing the error type is an API change.
    #[allow(clippy::result_unit_err)]
    pub fn update_app_id(&self, device_id: i64, app_id: i64) -> Result<(), ()> {
        let mut contexts = self.connection_contexts.write();
        if !self.device_registry.update_app_id(device_id, app_id) {
            return Err(());
        }
        for connection_id in self.connection_ids_for_device(device_id) {
            if let Some(context) = contexts.get_mut(&connection_id) {
                context.app_id = (app_id > 0).then_some(app_id);
            }
        }
        Ok(())
    }

    /// Finds the oldest device for a user based on connected_at timestamp.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    ///
    /// # Returns
    /// The device_id of the oldest device, or None if the user has no devices.
    fn find_oldest_device_for_user(&self, user_id: i64) -> Option<i64> {
        let device_ids = self.user_registry.get_user_devices(user_id)?;

        let mut oldest_device_id: Option<i64> = None;
        let mut oldest_time = None;

        for &device_id in &device_ids {
            if let Some(context) = self.device_registry.get_device_context(device_id) {
                if oldest_time.is_none() || Some(context.connected_at) < oldest_time {
                    oldest_time = Some(context.connected_at);
                    oldest_device_id = Some(device_id);
                }
            }
        }

        oldest_device_id
    }

    /// Disconnects a device and removes it from the registry.
    ///
    /// This method:
    /// 1. Removes the device from DeviceRegistry
    /// 2. Removes the device from UserRegistry (if it has a user_id)
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to disconnect
    ///
    /// # Returns
    /// The removed DeviceContext if it existed, None otherwise.
    ///
    /// # Requirements
    /// Validates: Requirements 13.6
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    ///
    /// // When a device disconnects:
    /// // let removed = registry.disconnect_device(device_id);
    /// ```
    pub fn disconnect_device(&self, device_id: i64) -> Option<DeviceContext> {
        self.disconnect_device_with_contexts(&mut self.connection_contexts.write(), device_id)
    }

    /// Removes all the device's connections while registration and teardown are serialized.
    fn disconnect_device_with_contexts(
        &self,
        contexts: &mut HashMap<String, ConnectionContext>,
        device_id: i64,
    ) -> Option<DeviceContext> {
        let device = self.remove_device_context(device_id)?;
        for connection_id in self.connection_ids_for_device(device_id) {
            if let Some(context) = contexts.remove(&connection_id) {
                self.remove_connection_indexes(&context);
            }
        }
        Some(device)
    }

    /// Removes a single connection by id while preserving other same-device connections.
    pub fn unregister_connection(&self, connection_id: &str) -> Option<ConnectionContext> {
        let mut contexts = self.connection_contexts.write();
        let removed = contexts.remove(connection_id)?;
        self.remove_connection_indexes(&removed);
        self.refresh_device_context(&contexts, &removed);
        Some(removed)
    }

    /// Observes the current role without cloning the rest of the connection context.
    pub fn connection_role(&self, connection_id: &str) -> Option<ConnectionRole> {
        self.connection_contexts
            .read()
            .get(connection_id)
            .map(|context| context.role)
    }

    /// Updates one connection role. `FileTransferOnly` is sticky.
    // Public registry API returns Err(()) for "not found"; changing the error type is an API change.
    #[allow(clippy::result_unit_err)]
    pub fn mark_connection_role(
        &self,
        connection_id: &str,
        role: ConnectionRole,
    ) -> Result<ConnectionRole, ()> {
        let mut contexts = self.connection_contexts.write();
        let context = contexts.get_mut(connection_id).ok_or(())?;
        if context.role == ConnectionRole::FileTransferOnly
            && role != ConnectionRole::FileTransferOnly
        {
            return Ok(context.role);
        }
        context.role = role;
        Ok(context.role)
    }

    /// Installs a redeemed gate on the freshly bound, negotiated connection before its first request.
    pub fn restore_resume_gate(&self, connection_id: &str, gate: ResumeGate) -> bool {
        let mut contexts = self.connection_contexts.write();
        let Some(context) = contexts.get_mut(connection_id) else {
            return false;
        };
        if context.role != ConnectionRole::Pending || !context.message_envelope_v2() {
            return false;
        }
        context.role = gate.into();
        if gate == ResumeGate::Synchronized {
            context.envelope_connection_sync.open_push_gate();
        }
        true
    }

    /// Selects a pending connection's RPC role and returns its authoritative current role.
    /// Passing `Pending` only observes the role, including for invalid first RPCs.
    pub(super) fn select_connection_role(
        &self,
        connection_id: &str,
        requested: ConnectionRole,
    ) -> Option<ConnectionRole> {
        let mut contexts = self.connection_contexts.write();
        let context = contexts.get_mut(connection_id)?;
        if context.role == ConnectionRole::Pending {
            context.role = requested;
        }
        Some(context.role)
    }

    /// Bind a connection to a verified authorization session without changing
    /// any sibling connections for the same device.
    // Public registry API returns Err(()) for "not found"; changing the error type is an API change.
    #[allow(clippy::result_unit_err)]
    // Established public signature used by callers; bundling args would change the API.
    #[allow(clippy::too_many_arguments)]
    pub fn bind_authenticated_connection(
        &self,
        connection_id: &str,
        device_id: i64,
        session_id: i64,
        user_id: i64,
        app_id: i64,
        auth_session_id: String,
        tenant_id: String,
    ) -> Result<(), ()> {
        if device_id <= 0
            || session_id <= 0
            || user_id <= 0
            || app_id <= 0
            || auth_session_id.trim().is_empty()
            || tenant_id.trim().is_empty()
        {
            return Err(());
        }

        let mut contexts = self.connection_contexts.write();
        let context = contexts.get_mut(connection_id).ok_or(())?;
        if context.device_id != device_id
            || (context.session_id != 0 && context.session_id != session_id)
            || context.user_id.is_some_and(|existing| existing != user_id)
            || context.app_id.is_some_and(|existing| existing != app_id)
            || context
                .auth_session_id
                .as_deref()
                .is_some_and(|existing| existing != auth_session_id)
            || context
                .tenant_id
                .as_deref()
                .is_some_and(|existing| existing != tenant_id)
        {
            return Err(());
        }
        let old_user_id = context.user_id.replace(user_id);
        context.session_id = session_id;
        context.app_id = Some(app_id);
        context.auth_session_id = Some(auth_session_id);
        context.tenant_id = Some(tenant_id);
        context.last_activity = Instant::now();

        if old_user_id.is_none() {
            self.user_connections
                .write()
                .entry(user_id)
                .or_default()
                .insert(connection_id.to_string());
        }
        Ok(())
    }

    pub fn get_connection_context(&self, connection_id: &str) -> Option<ConnectionContext> {
        self.connection_contexts.read().get(connection_id).cloned()
    }

    /// Snapshots the node-local v2 connections that can currently receive live updates.
    pub fn pushable_envelope_connections(&self) -> Vec<ConnectionContext> {
        self.connection_contexts
            .read()
            .values()
            .filter(|context| context.message_envelope_v2() && context.accepts_updates())
            .cloned()
            .collect()
    }

    /// Snapshots authenticated platform business connections that can receive live updates.
    pub fn pushable_platform_connections(&self) -> Vec<ConnectionContext> {
        self.connection_contexts
            .read()
            .values()
            .filter(|context| {
                context.accepts_updates()
                    && context.user_id.is_some()
                    && context.app_id.is_some()
                    && context.tenant_id.is_some()
                    && context.auth_session_id.is_some()
            })
            .cloned()
            .collect()
    }

    pub fn connection_metadata(&self, connection_id: &str) -> Option<ConnectionMetadata> {
        self.get_connection_context(connection_id)
            .map(|context| ConnectionMetadata {
                connection_id: context.connection_id,
                device_id: context.device_id,
                user_id: context.user_id,
                app_id: context.app_id,
                node_id: context.node_id,
                session_id: context.session_id,
                role: context.role,
                connected_at: context.connected_at,
                last_seen: context.last_activity,
            })
    }

    /// Returns the user's live connections that accept updates.
    pub fn normal_connections_for_user(&self, user_id: i64) -> Vec<ConnectionContext> {
        self.indexed_normal_connections(&self.user_connections, user_id)
    }

    /// Returns normal update connections bound to one verified application.
    pub fn normal_connections_for_user_for_app(
        &self,
        user_id: i64,
        app_id: i64,
    ) -> Vec<ConnectionContext> {
        if app_id <= 0 {
            return Vec::new();
        }
        self.normal_connections_for_user(user_id)
            .into_iter()
            .filter(|context| context.app_id == Some(app_id))
            .collect()
    }

    /// Returns the device's live connections that accept updates.
    pub fn normal_connections_for_device(&self, device_id: i64) -> Vec<ConnectionContext> {
        self.indexed_normal_connections(&self.device_connections, device_id)
    }

    fn connection_ids_for_device(&self, device_id: i64) -> Vec<String> {
        self.device_connections
            .read()
            .get(&device_id)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Takes a consistent snapshot while preventing connection IDs from changing ownership.
    fn indexed_normal_connections(
        &self,
        index: &RwLock<HashMap<i64, HashSet<String>>>,
        key: i64,
    ) -> Vec<ConnectionContext> {
        let contexts = self.connection_contexts.read();
        let index = index.read();
        index
            .get(&key)
            .into_iter()
            .flatten()
            .filter_map(|connection_id| contexts.get(connection_id))
            .filter(|context| context.accepts_updates())
            .cloned()
            .collect()
    }

    fn add_connection_indexes(&self, context: &ConnectionContext) {
        self.device_connections
            .write()
            .entry(context.device_id)
            .or_default()
            .insert(context.connection_id.clone());
        if let Some(user_id) = context.user_id {
            self.user_connections
                .write()
                .entry(user_id)
                .or_default()
                .insert(context.connection_id.clone());
        }
    }

    fn remove_connection_indexes(&self, context: &ConnectionContext) {
        {
            let mut device_connections = self.device_connections.write();
            if let Some(ids) = device_connections.get_mut(&context.device_id) {
                ids.remove(&context.connection_id);
                if ids.is_empty() {
                    device_connections.remove(&context.device_id);
                }
            }
        }
        if let Some(user_id) = context.user_id {
            let mut user_connections = self.user_connections.write();
            if let Some(ids) = user_connections.get_mut(&user_id) {
                ids.remove(&context.connection_id);
                if ids.is_empty() {
                    user_connections.remove(&user_id);
                }
            }
        }
    }

    /// Updates the connection-level user index while the caller holds the connection write lock.
    fn update_connection_user_id_for_device(
        &self,
        contexts: &mut HashMap<String, ConnectionContext>,
        device_id: i64,
        user_id: i64,
    ) {
        for connection_id in self.connection_ids_for_device(device_id) {
            let Some(context) = contexts.get_mut(&connection_id) else {
                continue;
            };
            let old_user_id = context.user_id.replace(user_id);
            let mut user_connections = self.user_connections.write();
            if let Some(old_user_id) = old_user_id.filter(|&old| old != user_id) {
                if let Some(ids) = user_connections.get_mut(&old_user_id) {
                    ids.remove(&connection_id);
                    if ids.is_empty() {
                        user_connections.remove(&old_user_id);
                    }
                }
            }
            user_connections
                .entry(user_id)
                .or_default()
                .insert(connection_id);
        }
    }

    /// Gets a device context by device_id.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to look up
    ///
    /// # Returns
    /// Some(DeviceContext) if the device is registered, None otherwise.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    ///
    /// let context = registry.get_device_context(12345);
    /// ```
    pub fn get_device_context(&self, device_id: i64) -> Option<DeviceContext> {
        self.device_registry.get_device_context(device_id)
    }

    /// Gets all device IDs for a user.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier to look up
    ///
    /// # Returns
    /// A vector of device_ids for the user, or an empty vector if the user has no devices.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    ///
    /// let devices = registry.get_user_devices(12345);
    /// ```
    pub fn get_user_devices(&self, user_id: i64) -> Vec<i64> {
        self.user_registry
            .get_user_devices(user_id)
            .map(|set| set.into_iter().collect())
            .unwrap_or_default()
    }

    /// Gets all authenticated devices (devices with non-null user_id).
    ///
    /// # Returns
    /// A vector of DeviceContext where `user_id` is `Some(_)`.
    pub fn get_authenticated_devices(&self) -> Vec<DeviceContext> {
        self.device_registry
            .all_device_contexts()
            .into_iter()
            .filter(|context| context.user_id.is_some())
            .collect()
    }

    /// Returns the number of registered devices.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    /// assert_eq!(registry.device_count(), 0);
    /// ```
    pub fn device_count(&self) -> usize {
        self.device_registry.device_count()
    }

    /// Returns the number of users with at least one device.
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{OnlineDeviceRegistry, OnlineRegistryConfig};
    ///
    /// let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
    /// assert_eq!(registry.user_count(), 0);
    /// ```
    pub fn user_count(&self) -> usize {
        self.user_registry.user_count()
    }

    /// Checks if a device is registered.
    ///
    /// # Arguments
    /// * `device_id` - The device identifier to check
    ///
    /// # Returns
    /// true if the device is registered, false otherwise.
    pub fn contains_device(&self, device_id: i64) -> bool {
        self.device_registry.contains_device(device_id)
    }

    /// Checks if a user has any devices registered.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier to check
    ///
    /// # Returns
    /// true if the user has at least one device, false otherwise.
    pub fn contains_user(&self, user_id: i64) -> bool {
        self.user_registry.contains_user(user_id)
    }

    /// Gets the number of devices for a specific user.
    ///
    /// # Arguments
    /// * `user_id` - The user identifier
    ///
    /// # Returns
    /// The number of devices for the user.
    pub fn device_count_for_user(&self, user_id: i64) -> usize {
        self.user_registry.device_count_for_user(user_id)
    }
}

impl Default for OnlineDeviceRegistry {
    fn default() -> Self {
        Self::new(OnlineRegistryConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ProtocolResult;
    use crate::transport::connection::Connection;
    use async_trait::async_trait;

    // Mock Connection for testing
    struct MockConnection {
        id: String,
    }

    impl MockConnection {
        fn new(id: String) -> Self {
            Self { id }
        }
    }

    /// Test capture sink: observes serialized wire2 messages.
    impl crate::wire2::channel::SecureSink for MockConnection {}

    #[async_trait]
    impl Connection for MockConnection {
        async fn send(&mut self, _data: &[u8]) -> ProtocolResult<()> {
            Ok(())
        }

        async fn receive(&mut self) -> ProtocolResult<Vec<u8>> {
            Ok(vec![])
        }

        async fn close(&mut self) -> ProtocolResult<()> {
            Ok(())
        }

        fn is_connected(&self) -> bool {
            true
        }

        fn connection_id(&self) -> String {
            self.id.clone()
        }

        fn remote_addr(&self) -> Option<String> {
            Some("127.0.0.1:8080".to_string())
        }
    }

    fn create_test_context(device_id: i64) -> DeviceContext {
        let connection = MockConnection::new(format!("conn-{}", device_id));
        DeviceContext::new(device_id, connection)
    }

    #[test]
    fn test_online_registry_new() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        assert_eq!(registry.device_count(), 0);
        assert_eq!(registry.user_count(), 0);
    }

    #[test]
    fn test_online_registry_register_device() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(12345);

        registry.register_device(context);

        assert_eq!(registry.device_count(), 1);
        assert!(registry.contains_device(12345));

        let retrieved = registry.get_device_context(12345);
        assert!(retrieved.is_some());
        assert_eq!(retrieved.unwrap().user_id, None);
    }

    #[test]
    fn test_online_registry_update_user_id() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(12345);

        registry.register_device(context);

        let result = registry.update_user_id(12345, 67890);
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), None); // No device disconnected

        // Verify device has user_id
        let retrieved = registry.get_device_context(12345).unwrap();
        assert_eq!(retrieved.user_id, Some(67890));

        // Verify user registry updated
        assert_eq!(registry.user_count(), 1);
        assert!(registry.contains_user(67890));
        assert_eq!(registry.device_count_for_user(67890), 1);

        let user_devices = registry.get_user_devices(67890);
        assert_eq!(user_devices.len(), 1);
        assert!(user_devices.contains(&12345));
    }

    #[test]
    fn test_online_registry_update_user_id_nonexistent_device() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());

        let result = registry.update_user_id(99999, 67890);
        assert!(result.is_err());
    }

    #[test]
    fn test_online_registry_update_app_id() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(12345);

        registry.register_device(context);
        let result = registry.update_app_id(12345, 5001);
        assert!(result.is_ok());

        let retrieved = registry.get_device_context(12345).unwrap();
        assert_eq!(retrieved.app_id, Some(5001));
    }

    #[test]
    fn test_online_registry_update_app_id_nonexistent_device() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let result = registry.update_app_id(99999, 5001);
        assert!(result.is_err());
    }

    #[test]
    fn test_online_registry_disconnect_device() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(12345);

        registry.register_device(context);
        registry.update_user_id(12345, 67890).unwrap();

        let removed = registry.disconnect_device(12345);
        assert!(removed.is_some());
        assert_eq!(removed.unwrap().device_id, 12345);

        // Verify device removed from both registries
        assert_eq!(registry.device_count(), 0);
        assert!(!registry.contains_device(12345));
        assert_eq!(registry.user_count(), 0); // User removed when last device removed
        assert!(!registry.contains_user(67890));
    }

    #[test]
    fn test_online_registry_disconnect_device_without_user() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(12345);

        registry.register_device(context);

        let removed = registry.disconnect_device(12345);
        assert!(removed.is_some());
        assert_eq!(registry.device_count(), 0);
    }

    #[test]
    fn test_online_registry_multiple_devices_per_user() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());

        // Register 3 devices for the same user
        for i in 1..=3 {
            let context = create_test_context(i);
            registry.register_device(context);
            registry.update_user_id(i, 100).unwrap();
        }

        assert_eq!(registry.device_count(), 3);
        assert_eq!(registry.user_count(), 1);
        assert_eq!(registry.device_count_for_user(100), 3);

        let user_devices = registry.get_user_devices(100);
        assert_eq!(user_devices.len(), 3);
        assert!(user_devices.contains(&1));
        assert!(user_devices.contains(&2));
        assert!(user_devices.contains(&3));
    }

    #[test]
    fn test_online_registry_max_devices_enforcement() {
        let config = OnlineRegistryConfig {
            max_devices_per_user: Some(2),
        };
        let registry = OnlineDeviceRegistry::new(config);

        // Register 2 devices for user
        let context1 = create_test_context(1);
        registry.register_device(context1);
        std::thread::sleep(crate::time::Duration::from_millis(10));

        let context2 = create_test_context(2);
        registry.register_device(context2);

        registry.update_user_id(1, 100).unwrap();
        registry.update_user_id(2, 100).unwrap();

        assert_eq!(registry.device_count_for_user(100), 2);

        // Register 3rd device - should disconnect oldest (device 1)
        std::thread::sleep(crate::time::Duration::from_millis(10));
        let context3 = create_test_context(3);
        registry.register_device(context3);

        let result = registry.update_user_id(3, 100);
        assert!(result.is_ok());

        let disconnected = result.unwrap();
        assert!(disconnected.is_some());
        assert_eq!(disconnected.unwrap(), 1); // Oldest device disconnected

        // Verify only 2 devices remain
        assert_eq!(registry.device_count_for_user(100), 2);
        assert!(!registry.contains_device(1));
        assert!(registry.contains_device(2));
        assert!(registry.contains_device(3));
    }

    #[test]
    fn test_online_registry_max_devices_unlimited() {
        let config = OnlineRegistryConfig {
            max_devices_per_user: None, // Unlimited
        };
        let registry = OnlineDeviceRegistry::new(config);

        // Register 10 devices for the same user
        for i in 1..=10 {
            let context = create_test_context(i);
            registry.register_device(context);
            let result = registry.update_user_id(i, 100);
            assert!(result.is_ok());
            assert_eq!(result.unwrap(), None); // No device disconnected
        }

        assert_eq!(registry.device_count_for_user(100), 10);
        assert_eq!(registry.device_count(), 10);
    }

    #[test]
    fn test_online_registry_get_user_devices_empty() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());

        let devices = registry.get_user_devices(99999);
        assert_eq!(devices.len(), 0);
    }

    #[test]
    fn test_online_registry_get_authenticated_devices() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());

        registry.register_device(create_test_context(1));
        registry.register_device(create_test_context(2));
        registry.register_device(create_test_context(3));

        registry.update_user_id(1, 100).unwrap();
        registry.update_user_id(3, 300).unwrap();

        let authenticated = registry.get_authenticated_devices();
        assert_eq!(authenticated.len(), 2);

        let mut device_ids: Vec<i64> = authenticated.iter().map(|ctx| ctx.device_id).collect();
        device_ids.sort();
        assert_eq!(device_ids, vec![1, 3]);

        assert!(authenticated.iter().all(|ctx| ctx.user_id.is_some()));
    }

    #[test]
    fn test_online_registry_bidirectional_consistency() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());

        // Register devices for multiple users
        for user_id in 1..=3 {
            for device_offset in 0..2 {
                let device_id = user_id * 100 + device_offset;
                let context = create_test_context(device_id);
                registry.register_device(context);
                registry.update_user_id(device_id, user_id).unwrap();
            }
        }

        // Verify forward lookup (device_id -> user_id)
        for user_id in 1..=3 {
            for device_offset in 0..2 {
                let device_id = user_id * 100 + device_offset;
                let context = registry.get_device_context(device_id).unwrap();
                assert_eq!(context.user_id, Some(user_id));
            }
        }

        // Verify reverse lookup (user_id -> device_ids)
        for user_id in 1..=3 {
            let devices = registry.get_user_devices(user_id);
            assert_eq!(devices.len(), 2);
            assert!(devices.contains(&(user_id * 100)));
            assert!(devices.contains(&(user_id * 100 + 1)));
        }
    }

    #[test]
    fn test_online_registry_default() {
        let registry = OnlineDeviceRegistry::default();
        assert_eq!(registry.device_count(), 0);
        assert_eq!(registry.user_count(), 0);
    }

    /// Replacing the handshake device ID keeps exactly one device for the same socket.
    #[test]
    fn should_remove_provisional_device_when_connection_rebinds() {
        let registry = OnlineDeviceRegistry::default();
        registry.register_device(create_test_context(42));

        registry.register_device(DeviceContext::new(
            84,
            MockConnection::new("conn-42".to_string()),
        ));

        assert_eq!(registry.device_count(), 1);
        assert!(!registry.contains_device(42));
        assert_eq!(
            registry
                .get_connection_context("conn-42")
                .unwrap()
                .device_id,
            84
        );
    }

    /// The device lookup follows a surviving sibling and is empty when it closes.
    #[test]
    fn should_retain_only_live_device_sink_when_sibling_disconnects() {
        let registry = OnlineDeviceRegistry::default();
        registry.register_device(create_test_context(42));
        registry.register_device(DeviceContext::new(
            42,
            MockConnection::new("conn-42-file".to_string()),
        ));
        registry.update_user_id(42, 700).unwrap();
        registry.update_app_id(42, 900).unwrap();

        registry.unregister_connection("conn-42-file").unwrap();

        let remaining = registry.get_device_context(42).unwrap();
        assert_eq!(remaining.connection_id, "conn-42");
        assert_eq!(remaining.user_id, Some(700));
        assert_eq!(remaining.app_id, Some(900));
        assert_eq!(registry.get_user_devices(700), [42]);

        registry.unregister_connection("conn-42").unwrap();
        assert_eq!(registry.device_count(), 0);
        assert!(!registry.contains_user(700));
    }

    #[test]
    fn same_device_can_have_normal_and_file_connections() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(42);

        registry.register_device(context.clone());
        registry.update_user_id(42, 700).unwrap();
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();

        let file_connection = MockConnection::new("conn-42-file".to_string());
        let file_context = DeviceContext::new(42, file_connection);
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-file".to_string(),
            1,
            ConnectionRole::FileTransferOnly,
            &file_context,
        ));
        registry.update_user_id(42, 700).unwrap();

        let normal_for_user = registry.normal_connections_for_user(700);
        assert_eq!(normal_for_user.len(), 1);
        assert_eq!(normal_for_user[0].connection_id, "conn-42");

        let normal_for_device = registry.normal_connections_for_device(42);
        assert_eq!(normal_for_device.len(), 1);
        assert_eq!(normal_for_device[0].connection_id, "conn-42");
    }

    #[test]
    fn connection_metadata_contains_cluster_routing_fields() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(42);

        registry.register_device(context.clone());
        registry.update_user_id(42, 700).unwrap();
        registry.update_app_id(42, 900).unwrap();
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();

        let normal = registry
            .connection_metadata("conn-42")
            .expect("normal connection metadata");
        assert_eq!(normal.connection_id, "conn-42");
        assert_eq!(normal.device_id, 42);
        assert_eq!(normal.user_id, Some(700));
        assert_eq!(normal.app_id, Some(900));
        assert_eq!(normal.node_id.as_deref(), Some("local"));
        assert_eq!(normal.role, ConnectionRole::Normal);
        assert_eq!(normal.last_seen, normal.connected_at);

        let file_connection = MockConnection::new("conn-42-file".to_string());
        let file_context = DeviceContext::new(42, file_connection);
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-file".to_string(),
            1,
            ConnectionRole::FileTransferOnly,
            &file_context,
        ));
        registry.update_user_id(42, 700).unwrap();
        registry.update_app_id(42, 900).unwrap();

        let file = registry
            .connection_metadata("conn-42-file")
            .expect("file connection metadata");
        assert_eq!(file.connection_id, "conn-42-file");
        assert_eq!(file.user_id, Some(700));
        assert_eq!(file.app_id, Some(900));
        assert_eq!(file.node_id.as_deref(), Some("local"));
        assert_eq!(file.role, ConnectionRole::FileTransferOnly);
    }

    #[test]
    fn unregister_one_connection_keeps_other_connections() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let context = create_test_context(42);

        registry.register_device(context.clone());
        registry.update_user_id(42, 700).unwrap();
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();

        let file_connection = MockConnection::new("conn-42-file".to_string());
        let file_context = DeviceContext::new(42, file_connection);
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-file".to_string(),
            1,
            ConnectionRole::FileTransferOnly,
            &file_context,
        ));
        registry.update_user_id(42, 700).unwrap();

        let removed = registry.unregister_connection("conn-42-file");
        assert!(removed.is_some());
        assert!(registry.get_connection_context("conn-42-file").is_none());
        assert!(registry.get_connection_context("conn-42").is_some());

        let normal_for_user = registry.normal_connections_for_user(700);
        assert_eq!(normal_for_user.len(), 1);
        assert_eq!(normal_for_user[0].connection_id, "conn-42");
    }

    // ============================================================================
    // Property-Based Tests
    // ============================================================================

    use proptest::prelude::*;

    /// Feature: message-client-server, Property 33: Post-Handshake Device Registration
    /// Validates: Requirements 13.2
    ///
    /// After handshake, verify device is registered with user_id = None.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_post_handshake_registration(device_id in 1i64..1_000_000i64) {
            let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
            let context = create_test_context(device_id);

            // Register device (simulating post-handshake)
            registry.register_device(context);

            // Verify device is registered
            prop_assert!(
                registry.contains_device(device_id),
                "Device should be registered after handshake"
            );

            // Verify device has user_id = None
            let retrieved = registry.get_device_context(device_id);
            prop_assert!(retrieved.is_some(), "Device context should be retrievable");

            let device_context = retrieved.unwrap();
            prop_assert_eq!(
                device_context.user_id,
                None,
                "Device should have user_id = None after handshake"
            );
            prop_assert_eq!(
                device_context.device_id,
                device_id,
                "Device ID should match"
            );
        }
    }

    /// Feature: message-client-server, Property 36: Disconnect Removes From Registry
    /// Validates: Requirements 13.6
    ///
    /// After disconnect, verify device is removed from registry.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_disconnect_removes_from_registry(
            device_id in 1i64..1_000_000i64,
            user_id in 1i64..1_000_000i64,
        ) {
            let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
            let context = create_test_context(device_id);

            // Register device and associate with user
            registry.register_device(context);
            let update_result = registry.update_user_id(device_id, user_id);
            prop_assert!(update_result.is_ok(), "Should successfully update user_id");

            // Verify device is registered
            prop_assert!(registry.contains_device(device_id), "Device should be registered");
            prop_assert!(registry.contains_user(user_id), "User should be registered");

            // Disconnect the device
            let removed = registry.disconnect_device(device_id);
            prop_assert!(removed.is_some(), "Disconnect should return the removed context");

            // Verify device is removed from device registry
            prop_assert!(
                !registry.contains_device(device_id),
                "Device should be removed from device registry after disconnect"
            );
            prop_assert!(
                registry.get_device_context(device_id).is_none(),
                "Device context should not be retrievable after disconnect"
            );

            // Verify device is removed from user registry
            let user_devices = registry.get_user_devices(user_id);
            prop_assert!(
                !user_devices.contains(&device_id),
                "Device should be removed from user's device list"
            );

            // Verify user is removed if it was the last device
            prop_assert!(
                !registry.contains_user(user_id),
                "User should be removed when last device disconnects"
            );
        }
    }

    /// Feature: message-client-server, Property 37: Max Devices Enforcement
    /// Validates: Requirements 13.8
    ///
    /// At max limit, verify new connection disconnects oldest device.
    proptest! {
        #![proptest_config(ProptestConfig::with_cases(100))]

        #[test]
        fn prop_max_devices_enforcement(
            user_id in 1i64..1_000_000i64,
            max_devices in 1usize..10usize,
            extra_devices in 1usize..5usize,
        ) {
            let config = OnlineRegistryConfig {
                max_devices_per_user: Some(max_devices),
            };
            let registry = OnlineDeviceRegistry::new(config);

            // Register max_devices devices for the user
            let mut device_ids = Vec::new();
            for i in 0..max_devices {
                let device_id = (user_id * 1000) + i as i64;
                device_ids.push(device_id);

                let context = create_test_context(device_id);
                registry.register_device(context);

                // Small delay to ensure different connected_at timestamps
                std::thread::sleep(crate::time::Duration::from_millis(1));

                let result = registry.update_user_id(device_id, user_id);
                prop_assert!(result.is_ok(), "Should successfully register device {}", i);

                // For the first max_devices, no device should be disconnected
                if i < max_devices {
                    prop_assert_eq!(
                        result.unwrap(),
                        None,
                        "No device should be disconnected when under limit"
                    );
                }
            }

            // Verify we have exactly max_devices
            prop_assert_eq!(
                registry.device_count_for_user(user_id),
                max_devices,
                "Should have exactly max_devices registered"
            );

            // Register extra_devices more devices - each should disconnect the oldest
            for i in 0..extra_devices {
                let new_device_id = (user_id * 1000) + (max_devices + i) as i64;
                let context = create_test_context(new_device_id);
                registry.register_device(context);

                std::thread::sleep(crate::time::Duration::from_millis(1));

                let result = registry.update_user_id(new_device_id, user_id);
                prop_assert!(result.is_ok(), "Should successfully register new device");

                let disconnected = result.unwrap();
                prop_assert!(
                    disconnected.is_some(),
                    "Should disconnect a device when at max limit"
                );

                let disconnected_id = disconnected.unwrap();

                // Verify the disconnected device is no longer in the registry
                prop_assert!(
                    !registry.contains_device(disconnected_id),
                    "Disconnected device {} should be removed from registry",
                    disconnected_id
                );

                // Verify we still have exactly max_devices
                prop_assert_eq!(
                    registry.device_count_for_user(user_id),
                    max_devices,
                    "Should maintain max_devices limit"
                );

                // Verify the new device is registered
                prop_assert!(
                    registry.contains_device(new_device_id),
                    "New device should be registered"
                );
            }

            // Final verification: exactly max_devices should be registered
            prop_assert_eq!(
                registry.device_count_for_user(user_id),
                max_devices,
                "Final device count should equal max_devices"
            );
        }
    }

    #[test]
    fn inbox_delivery_is_monotonic_and_scoped_to_an_authenticated_connection() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let device = create_test_context(42);
        registry.register_device(device.clone());
        let pending = registry.get_connection_context("conn-42").unwrap();
        assert!(!pending.initialize_inbox_delivery(1));
        assert!(!pending.advance_inbox_delivery(7));
        assert_eq!(pending.delivered_inbox_qts(), None);

        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();
        let unauthenticated = registry.get_connection_context("conn-42").unwrap();
        assert!(!unauthenticated.advance_inbox_delivery(7));
        assert_eq!(unauthenticated.delivered_inbox_qts(), None);
        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .unwrap();
        let current = registry.get_connection_context("conn-42").unwrap();
        let observer = registry.get_connection_context("conn-42").unwrap();
        let wide_qts = 1_i64 << 32;
        assert!(!current.initialize_inbox_delivery(-1));
        assert!(current.initialize_inbox_delivery(0));
        assert_eq!(observer.delivered_inbox_qts(), Some(0));
        assert!(current.advance_inbox_delivery(wide_qts));
        assert!(!observer.initialize_inbox_delivery(wide_qts + 1));
        assert!(!observer.advance_inbox_delivery(1));
        assert_eq!(observer.delivered_inbox_qts(), Some(wide_qts));

        let peer = DeviceContext::new(42, MockConnection::new("conn-42-peer".to_string()));
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-peer".to_string(),
            2,
            ConnectionRole::FileTransferOnly,
            &peer,
        ));
        registry
            .bind_authenticated_connection(
                "conn-42-peer",
                42,
                2,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .unwrap();
        let file_only = registry.get_connection_context("conn-42-peer").unwrap();
        assert!(!file_only.advance_inbox_delivery(wide_qts + 2));
        assert_eq!(file_only.delivered_inbox_qts(), None);

        registry.unregister_connection("conn-42").unwrap();
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42".to_string(),
            3,
            ConnectionRole::Normal,
            &device,
        ));
        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                3,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .unwrap();
        let resumed = registry.get_connection_context("conn-42").unwrap();
        assert_eq!(resumed.delivered_inbox_qts(), None);
        assert!(resumed.advance_inbox_delivery(3));
        assert_eq!(resumed.delivered_inbox_qts(), Some(3));
    }

    #[test]
    fn only_a_matching_successful_inbox_response_advances_delivery() {
        use crate::protocol::{
            api_response, ApiMethodId, ApiRequest, ApiResponse, MessagesGetInboxResponse,
        };
        use prost::Message;

        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        registry.register_device(create_test_context(42));
        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .unwrap();
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();
        let context = registry.get_connection_context("conn-42").unwrap();
        let request = ApiRequest {
            request_id: 3,
            method_id: ApiMethodId::ApiMessagesGetInbox as i32,
            app_id: 900,
            ..Default::default()
        };
        let page = MessagesGetInboxResponse {
            covered_qts: (1_i64 << 32) + 1,
            head_qts: (1_i64 << 32) + 2,
            has_more: true,
            ..Default::default()
        };
        let good = ApiResponse {
            success: true,
            request_id: request.request_id,
            app_id: 900,
            result: Some(api_response::Result::Data(page.encode_to_vec())),
            ..Default::default()
        };

        for rejected in [
            ApiResponse {
                success: false,
                ..good.clone()
            },
            ApiResponse {
                request_id: 4,
                ..good.clone()
            },
            ApiResponse {
                app_id: 901,
                ..good.clone()
            },
            ApiResponse {
                result: Some(api_response::Result::Data(vec![0xff])),
                ..good.clone()
            },
            ApiResponse {
                result: Some(api_response::Result::Data(
                    MessagesGetInboxResponse {
                        covered_qts: page.head_qts + 1,
                        ..page.clone()
                    }
                    .encode_to_vec(),
                )),
                ..good.clone()
            },
        ] {
            assert!(!context.record_enqueued_inbox_response(&request, &rejected));
        }
        let legacy = ApiRequest {
            method_id: ApiMethodId::ApiUpdatesGetstate as i32,
            ..request.clone()
        };
        assert!(!context.record_enqueued_inbox_response(&legacy, &good));
        assert_eq!(context.delivered_inbox_qts(), None);

        assert!(context.record_enqueued_inbox_response(&request, &good));
        assert!(!context.record_enqueued_inbox_response(&request, &good));
        assert_eq!(context.delivered_inbox_qts(), Some(page.covered_qts));
    }

    /// Initialize a new connection from a successfully enqueued v2 state exactly once.
    #[test]
    fn only_the_first_enqueued_v2_state_initializes_inbox_delivery() {
        use crate::protocol::{
            api_response, ApiMethodId, ApiRequest, ApiResponse, SyncState, UpdatesGetStateResponse,
            UpdatesState,
        };
        use prost::Message;

        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        registry.register_device(create_test_context(42));
        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .unwrap();
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .unwrap();
        let context = registry.get_connection_context("conn-42").unwrap();
        let request = ApiRequest {
            request_id: 3,
            method_id: ApiMethodId::ApiUpdatesGetstate as i32,
            app_id: 900,
            ..Default::default()
        };
        let response = |qts: Option<i64>| ApiResponse {
            success: true,
            request_id: request.request_id,
            app_id: 900,
            result: Some(api_response::Result::Data(
                UpdatesGetStateResponse {
                    result: Some(UpdatesState::default()),
                    sync_state: qts.map(|qts| SyncState {
                        qts,
                        ..Default::default()
                    }),
                }
                .encode_to_vec(),
            )),
            ..Default::default()
        };

        assert!(!context.record_enqueued_inbox_response(&request, &response(None)));
        assert!(!context.record_enqueued_inbox_response(&request, &response(Some(-1))));
        let qts = (1_i64 << 32) + 17;
        let mut foreign = response(Some(qts));
        foreign.app_id = 901;
        assert!(!context.record_enqueued_inbox_response(&request, &foreign));
        assert_eq!(context.delivered_inbox_qts(), None);

        assert!(context.record_enqueued_inbox_response(&request, &response(Some(qts))));
        assert_eq!(context.delivered_inbox_qts(), Some(qts));
        assert!(context.advance_inbox_delivery(qts + 3));
        assert!(!context.record_enqueued_inbox_response(&request, &response(Some(qts))));
        assert!(!context.record_enqueued_inbox_response(&request, &response(Some(qts + 6))));
        assert_eq!(context.delivered_inbox_qts(), Some(qts + 3));
    }

    /// Records only successful v2 differences from the authenticated connection's own queue.
    #[test]
    fn enqueued_v2_difference_advances_only_its_connection_inbox() {
        use crate::protocol::{
            api_response, updates_difference, ApiMethodId, ApiRequest, ApiResponse, SyncState,
            UpdatesDifference, UpdatesDifferenceSliceCtor, UpdatesDifferenceTooLongCtor,
            UpdatesGetDifferenceRequest, UpdatesGetDifferenceResponse,
        };
        use prost::Message;

        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        for (id, session, v2) in [("difference", 20, true), ("difference-sibling", 21, false)] {
            registry.register_device_with_envelope_negotiation(
                DeviceContext::new(42, MockConnection::new(id.to_string())),
                v2,
            );
            registry
                .bind_authenticated_connection(
                    id,
                    42,
                    session,
                    700,
                    900,
                    "auth-session-a".to_string(),
                    "tenant-a".to_string(),
                )
                .unwrap();
            registry
                .mark_connection_role(id, ConnectionRole::Normal)
                .unwrap();
        }
        let context = registry.get_connection_context("difference").unwrap();
        let sibling = registry
            .get_connection_context("difference-sibling")
            .unwrap();
        let qts = (1_i64 << 32) + 18;
        let state = |qts| SyncState {
            qts,
            ..Default::default()
        };
        let request = ApiRequest {
            request_id: 8,
            method_id: ApiMethodId::ApiUpdatesGetdifference as i32,
            app_id: 900,
            params: UpdatesGetDifferenceRequest {
                from_state: Some(state(qts - 1)),
                ..Default::default()
            }
            .encode_to_vec(),
            ..Default::default()
        };
        let response = |kind, sync_state| ApiResponse {
            success: true,
            request_id: request.request_id,
            app_id: 900,
            result: Some(api_response::Result::Data(
                UpdatesGetDifferenceResponse {
                    result: Some(UpdatesDifference { kind }),
                    sync_state,
                }
                .encode_to_vec(),
            )),
            ..Default::default()
        };
        let slice = || {
            Some(updates_difference::Kind::UpdatesDifferenceSlice(
                UpdatesDifferenceSliceCtor::default(),
            ))
        };
        let good = response(slice(), Some(state(qts)));
        let mut failure = good.clone();
        failure.success = false;
        let mut foreign = good.clone();
        foreign.app_id = 901;
        let mut legacy = request.clone();
        legacy.params.clear();
        assert!(!context.record_enqueued_inbox_response(&legacy, &good));
        assert!(!sibling.record_enqueued_inbox_response(&request, &good));
        for rejected in [
            failure,
            foreign,
            response(slice(), None),
            response(None, Some(state(qts))),
            response(slice(), Some(state(-1))),
        ] {
            assert!(!context.record_enqueued_inbox_response(&request, &rejected));
        }
        assert_eq!(context.delivered_inbox_qts(), None);
        assert!(context.record_enqueued_inbox_response(&request, &good));
        assert_eq!(context.delivered_inbox_qts(), Some(qts));
        assert_eq!(sibling.delivered_inbox_qts(), None);
        let restart = state(qts - 1);
        let too_long = response(
            Some(updates_difference::Kind::UpdatesDifferenceTooLong(
                UpdatesDifferenceTooLongCtor {
                    seq_too_long: true,
                    state: Some(restart.clone()),
                    ..Default::default()
                },
            )),
            Some(restart),
        );
        assert!(!context.record_enqueued_inbox_response(&request, &too_long));
        assert_eq!(context.delivered_inbox_qts(), Some(qts));
        assert!(context
            .record_enqueued_inbox_response(&request, &response(slice(), Some(state(qts + 2)))));
        assert_eq!(context.delivered_inbox_qts(), Some(qts + 2));
    }

    #[test]
    fn authenticated_binding_is_connection_scoped_and_immutable() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let device = create_test_context(42);
        registry.register_device(device.clone());
        let sibling = DeviceContext::new(42, MockConnection::new("conn-42-sibling".to_string()));
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-sibling".to_string(),
            2,
            ConnectionRole::Pending,
            &sibling,
        ));

        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .expect("first connection binding succeeds");

        let bound = registry
            .get_connection_context("conn-42")
            .expect("bound connection exists");
        assert_eq!(bound.user_id, Some(700));
        assert_eq!(bound.app_id, Some(900));
        assert_eq!(bound.auth_session_id.as_deref(), Some("auth-session-a"));

        let untouched = registry
            .get_connection_context("conn-42-sibling")
            .expect("sibling connection exists");
        assert_eq!(untouched.user_id, None);
        assert_eq!(untouched.app_id, None);
        assert_eq!(untouched.auth_session_id, None);

        assert!(registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                2,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .is_err());
        assert!(registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-b".to_string(),
                "tenant-a".to_string(),
            )
            .is_err());
    }

    #[test]
    fn normal_connections_for_user_for_app_excludes_other_application_connections() {
        let registry = OnlineDeviceRegistry::new(OnlineRegistryConfig::default());
        let device = create_test_context(42);
        registry.register_device(device.clone());
        registry
            .mark_connection_role("conn-42", ConnectionRole::Normal)
            .expect("primary connection should exist");

        let sibling = DeviceContext::new(42, MockConnection::new("conn-42-sibling".to_string()));
        registry.register_connection_context(ConnectionContext::from_device_context(
            "conn-42-sibling".to_string(),
            2,
            ConnectionRole::Normal,
            &sibling,
        ));

        registry
            .bind_authenticated_connection(
                "conn-42",
                42,
                1,
                700,
                900,
                "auth-session-a".to_string(),
                "tenant-a".to_string(),
            )
            .expect("first app connection should bind");
        registry
            .bind_authenticated_connection(
                "conn-42-sibling",
                42,
                2,
                700,
                901,
                "auth-session-b".to_string(),
                "tenant-b".to_string(),
            )
            .expect("second app connection should bind");

        let app_900_connections = registry.normal_connections_for_user_for_app(700, 900);
        assert_eq!(app_900_connections.len(), 1);
        assert_eq!(app_900_connections[0].connection_id, "conn-42");

        let app_901_connections = registry.normal_connections_for_user_for_app(700, 901);
        assert_eq!(app_901_connections.len(), 1);
        assert_eq!(app_901_connections[0].connection_id, "conn-42-sibling");
        assert!(registry
            .normal_connections_for_user_for_app(700, 0)
            .is_empty());
    }
}
