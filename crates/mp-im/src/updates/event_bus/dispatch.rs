//! Dispatches Updates events through IM stores and host-provided effects.

use super::authorization_policy::{
    AuthorizationPolicyCacheInvalidator, AuthorizationPolicyVersions,
};
use super::device_lifecycle::DeviceLifecycle;
use super::write_events::WriteEventApplier;
use crate::updates::traits::counters::QtsCounter;
use crate::updates::types::{PushNotification, UpdatePartitionKey, UpdatesEvent};

/// Supplies transport and platform effects while applying an Updates event.
pub trait UpdatesEventHost {
    /// Sends an online notification, optionally inheriting its publisher's trace.
    fn deliver(
        &self,
        notification: &PushNotification,
        traceparent: Option<&str>,
    ) -> Result<(), String>;

    /// Applies an administrative disconnect, session revocation, or moderation notification.
    fn handle_platform_event(&self, event: &UpdatesEvent) -> Result<(), String>;
}

/// Applies one decoded event using the stores and adapters selected for this batch.
pub struct UpdatesEventDispatcher<'a> {
    pub writes: WriteEventApplier<'a>,
    pub devices: DeviceLifecycle<'a>,
    pub qts_counter: &'a dyn QtsCounter,
    pub policy_versions: &'a AuthorizationPolicyVersions,
    pub policy_invalidator: Option<&'a dyn AuthorizationPolicyCacheInvalidator>,
}

impl UpdatesEventDispatcher<'_> {
    /// Applies one event and reports a recoverable processing error to the batch.
    pub fn dispatch(
        &self,
        event: &UpdatesEvent,
        host: &impl UpdatesEventHost,
        observe_replay: Option<impl FnOnce(usize, Option<u64>)>,
    ) -> Result<(), String> {
        match event {
            UpdatesEvent::WritePts(message) => self.writes.write_pts(message),
            UpdatesEvent::WriteQts(message) => self.writes.write_qts(message),
            UpdatesEvent::WriteChannel(message) => self.writes.write_channel(message),
            UpdatesEvent::WriteDeviceSeqUpdate {
                app_id,
                user_id,
                device_id,
                date,
                event_id,
                updates,
            } => self.writes.write_device_seq(
                *app_id,
                *user_id,
                *device_id,
                *date,
                event_id.as_deref(),
                updates,
            ),
            UpdatesEvent::QtsConfirmed {
                app_id,
                user_id,
                device_id,
                confirmed_qts,
            } => self.devices.confirm_event_qts(
                self.qts_counter,
                UpdatePartitionKey::Device {
                    app_id: *app_id,
                    user_id: *user_id,
                    device_id: *device_id,
                },
                *confirmed_qts,
            ),
            UpdatesEvent::PushNotification(notification) => host.deliver(notification, None),
            UpdatesEvent::TracedPushNotification {
                notification,
                traceparent,
            } => host.deliver(notification, Some(traceparent)),
            UpdatesEvent::DeviceOnline {
                app_id,
                user_id,
                device_id,
            } => self.devices.online(
                *app_id,
                *user_id,
                *device_id,
                observe_replay,
                |notification| host.deliver(notification, None),
            ),
            UpdatesEvent::DeviceOffline {
                app_id,
                user_id,
                device_id,
            } => self.devices.offline(*app_id, *user_id, *device_id),
            UpdatesEvent::DeviceLogout {
                app_id,
                user_id,
                device_id,
            } => self.devices.logout(*app_id, *user_id, *device_id),
            UpdatesEvent::AuthorizationPolicyChanged { .. } => {
                self.policy_versions.apply(event, self.policy_invalidator)
            }
            UpdatesEvent::AdminDisconnectUserConnections { .. }
            | UpdatesEvent::AuthorizationSessionRevoked { .. }
            | UpdatesEvent::ModerationReportCreated { .. } => host.handle_platform_event(event),
        }
    }
}
