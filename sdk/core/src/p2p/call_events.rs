//! Online call events from the authenticated Wire2 reader.

use std::sync::Arc;

use im_protocol::{
    protocol::{uk_update, P2pCallSignal, UkUpdate, UkUpdates, UpdateP2pCallStateCtor},
    wire2::{control::MESSAGE_ENVELOPE_V2, SessionHandle},
};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

use crate::{
    errors::{Result, SdkError},
    im::{session_rpc::SessionRpcTransport, sync::updates::types::extract_update_list},
    wire2_config::EnvelopeSyncScope,
};

use super::{
    account_call::{call_device, matches_call_link, terminal_call_state, valid_call_id},
    protocol::map_protocol_call_signal,
    P2pCallSignalRecord, P2pCallSignalType, P2pCallState, P2pDeviceTarget,
};

const CALL_EVENT_CAPACITY: usize = 64;

/// A call signal or terminal notice sent to the current device.
#[derive(Clone)]
pub enum Wire2P2pCallEvent {
    /// Opaque signal bytes and the original call and device coordinates.
    Signal(P2pCallSignalRecord),
    /// A server-authenticated rejection or hangup.
    Terminal {
        /// Call identifier.
        call_id: String,
        /// Confirmed terminal state.
        state: P2pCallState,
    },
}

/// A device-bound stream of online call events, independent of the account sync cursor.
pub struct Wire2P2pCallEvents {
    rpc: Arc<dyn SessionRpcTransport>,
    scope: EnvelopeSyncScope,
    link: SessionHandle,
    closed: CancellationToken,
    readiness: watch::Receiver<()>,
    pending: broadcast::Receiver<CallEventOnLink>,
}

impl Wire2P2pCallEvents {
    /// Waits for an event on the original link. A lag error reports that events were skipped.
    pub async fn recv(&mut self) -> Result<Wire2P2pCallEvent> {
        loop {
            self.require_link()?;
            let pending = tokio::select! {
                biased;
                () = self.closed.cancelled() => return Err(invalid_link()),
                changed = self.readiness.changed() => {
                    changed.map_err(|_| invalid_link())?;
                    continue;
                }
                pending = self.pending.recv() => pending,
            };
            self.require_link()?;
            match pending {
                Ok(pending) if Arc::ptr_eq(&self.link.session, &pending.link.session) => {
                    return Ok(pending.event);
                }
                Ok(_) => continue,
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    return Err(SdkError::Network(format!(
                        "Wire2 call stream skipped {skipped} events"
                    )));
                }
                Err(broadcast::error::RecvError::Closed) => return Err(invalid_link()),
            }
        }
    }

    /// Fails closed when the transport or authenticated identity changes.
    fn require_link(&self) -> Result<()> {
        if !self.closed.is_cancelled()
            && matches_call_link(self.rpc.as_ref(), &self.scope, &self.link)
        {
            Ok(())
        } else {
            Err(invalid_link())
        }
    }
}

/// Provides a bounded stream without blocking the wire reader or waiting on account storage.
#[derive(Clone)]
pub(crate) struct CallPushEvents(broadcast::Sender<CallEventOnLink>);

#[derive(Clone)]
struct CallEventOnLink {
    link: SessionHandle,
    event: Wire2P2pCallEvent,
}

impl CallPushEvents {
    /// Creates the bounded listener queue for one runtime.
    pub(crate) fn new() -> Self {
        Self(broadcast::channel(CALL_EVENT_CAPACITY).0)
    }

    /// Starts observing future events for the current v2 device.
    pub(crate) fn subscribe(
        &self,
        rpc: Arc<dyn SessionRpcTransport>,
        closed: CancellationToken,
        readiness: watch::Receiver<()>,
    ) -> Result<Wire2P2pCallEvents> {
        let scope = rpc
            .envelope_sync_scope()
            .filter(|scope| {
                call_device(scope).is_some() && rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2)
            })
            .ok_or_else(invalid_link)?;
        let link = rpc.wire2_sync_session().ok_or_else(invalid_link)?;
        let stream = Wire2P2pCallEvents {
            rpc,
            scope,
            link,
            closed,
            readiness,
            pending: self.0.subscribe(),
        };
        stream.require_link()?;
        Ok(stream)
    }

    /// Delivers scoped call events as a side effect of decoding an authenticated PUSH.
    pub(crate) fn observe(
        &self,
        scope: &EnvelopeSyncScope,
        link: &SessionHandle,
        updates: &UkUpdates,
    ) {
        if self.0.receiver_count() == 0 {
            return;
        }
        let Some(local) = call_device(scope) else {
            return;
        };
        for event in extract_update_list(updates)
            .iter()
            .filter_map(|update| project_event(&local, update))
        {
            let _ = self.0.send(CallEventOnLink {
                link: link.clone(),
                event,
            });
        }
    }
}

/// Accepts a signal only for the exact receiver. Terminal notices rely on authenticated device routing.
fn project_event(local: &P2pDeviceTarget, update: &UkUpdate) -> Option<Wire2P2pCallEvent> {
    match update.kind.as_ref()? {
        uk_update::Kind::UpdateP2pCallSignal(update) => {
            project_signal(local, update.signal.as_ref()?).map(Wire2P2pCallEvent::Signal)
        }
        uk_update::Kind::UpdateP2pCallState(update) => project_terminal(local.app_id, update),
        _ => None,
    }
}

/// Accepts a typed signal only for the exact local device.
pub(super) fn project_signal(
    local: &P2pDeviceTarget,
    signal: &P2pCallSignal,
) -> Option<P2pCallSignalRecord> {
    if signal.app_id != local.app_id
        || signal.target_account_id != local.account_id
        || signal.target_device_id != local.device_id
        || !valid_call_id(&signal.call_id)
        || signal.created_at <= 0
    {
        return None;
    }
    let signal = map_protocol_call_signal(signal).ok()?;
    (signal.signal_type != P2pCallSignalType::Unknown).then_some(signal)
}

/// Projects the gateway's terminal notice once its call and application references agree.
pub(super) fn project_terminal(
    app_id: i64,
    update: &UpdateP2pCallStateCtor,
) -> Option<Wire2P2pCallEvent> {
    if !valid_call_id(&update.call_id)
        || update.date <= 0
        || update.targets.is_empty()
        || !update.targets.iter().all(|target| {
            target.call_id == update.call_id
                && target.peer.as_ref().is_some_and(|peer| {
                    peer.app_id == app_id && peer.account_id > 0 && peer.device_id > 0
                })
        })
    {
        return None;
    }
    Some(Wire2P2pCallEvent::Terminal {
        call_id: update.call_id.clone(),
        state: terminal_call_state(&update.state)?,
    })
}

/// Reports a disconnected or replaced online event stream without disclosing the device.
fn invalid_link() -> SdkError {
    SdkError::Auth("online calls require the original authenticated Wire2 v2 device".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::{
        P2pCallDeviceTarget, P2pCallSignal, P2pCallSignalTypeValue, P2pDevicePeer,
        UpdateP2pCallSignalCtor, UpdateP2pCallStateCtor,
    };

    /// Filters other app, account and device coordinates even on an authenticated PUSH.
    #[test]
    fn should_project_only_signals_addressed_to_the_exact_local_device() {
        let local = P2pDeviceTarget::new(12, 9_007_199_254_740_993, 9_007_199_254_740_995);
        let mut signal = P2pCallSignal {
            call_id: "call-test".into(),
            app_id: local.app_id,
            sender_account_id: 23,
            sender_device_id: 25,
            target_account_id: local.account_id,
            target_device_id: local.device_id,
            signal_type: P2pCallSignalTypeValue::P2pCallSignalIce as i32,
            encrypted_signal: vec![12, 13],
            created_at: 1_700_000_000_000,
        };
        let project = |signal| {
            project_event(
                &local,
                &UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pCallSignal(
                        UpdateP2pCallSignalCtor {
                            signal: Some(signal),
                        },
                    )),
                },
            )
        };
        assert!(
            matches!(project(signal.clone()), Some(Wire2P2pCallEvent::Signal(record))
            if record.target_device_id == local.device_id && record.signal_type == P2pCallSignalType::Ice)
        );
        for (app, account, device) in [
            (local.app_id + 1, local.account_id, local.device_id),
            (local.app_id, local.account_id + 1, local.device_id),
            (local.app_id, local.account_id, local.device_id + 1),
        ] {
            signal.app_id = app;
            signal.target_account_id = account;
            signal.target_device_id = device;
            assert!(project(signal.clone()).is_none());
        }
        signal.target_device_id = local.device_id;
        signal.signal_type = P2pCallSignalTypeValue::P2pCallSignalUnknown as i32;
        assert!(project(signal).is_none());
    }

    /// Requires a final scoped call state before notifying listeners that a call ended.
    #[test]
    fn should_only_project_terminal_notices_with_canonical_call_targets() {
        let local = P2pDeviceTarget::new(12, 51, 53);
        let mut notice = UpdateP2pCallStateCtor {
            call_id: "call-test".into(),
            state: "ended".into(),
            date: 1_700_000_000_000,
            targets: vec![P2pCallDeviceTarget {
                call_id: "call-test".into(),
                peer: Some(P2pDevicePeer {
                    app_id: local.app_id,
                    account_id: 23,
                    device_id: 25,
                    ..Default::default()
                }),
                ..Default::default()
            }],
        };
        let project = |notice| {
            project_event(
                &local,
                &UkUpdate {
                    kind: Some(uk_update::Kind::UpdateP2pCallState(notice)),
                },
            )
        };
        assert!(matches!(project(notice.clone()),
            Some(Wire2P2pCallEvent::Terminal { state: P2pCallState::Ended, call_id }) if call_id == "call-test"));
        notice.state = "connecting".into();
        assert!(project(notice.clone()).is_none());
        notice.state = "ended".into();
        notice.targets[0].call_id = "other-call".into();
        assert!(project(notice).is_none());
    }
}
