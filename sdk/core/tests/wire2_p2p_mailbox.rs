#![cfg(all(feature = "p2p", not(target_arch = "wasm32")))]

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use im_protocol::protocol::{
    ApiMethodId, P2pMailboxAckDeleteRequest, P2pMailboxAckDeleteResponse, P2pMailboxItem,
    P2pMailboxPullRequest, P2pMailboxPullResponse, P2pPayloadTypeValue,
};
use mp_sdk_core::{
    errors::{Result, SdkError},
    group_channel_session::{AccountSession, SessionRpcTransport},
    wire2_config::EnvelopeSyncScope,
};
use prost::Message;

const APP: i64 = 91;
const USER: i64 = 9_007_199_254_740_993;
const DEVICE: i64 = 9_007_199_254_740_995;

#[derive(Default)]
struct Gateway {
    scope: Mutex<Option<EnvelopeSyncScope>>,
    next_scope: Mutex<Option<EnvelopeSyncScope>>,
    items: Mutex<Vec<P2pMailboxItem>>,
    ack: Mutex<P2pMailboxAckDeleteResponse>,
    pulls: Mutex<Vec<P2pMailboxPullRequest>>,
    acks: Mutex<Vec<P2pMailboxAckDeleteRequest>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for Gateway {
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        self.scope.lock().unwrap().clone()
    }

    async fn call(&self, _: i32, _: Vec<u8>) -> Result<i64> {
        panic!("the mailbox requires a confirmed response")
    }

    async fn call_with_response(&self, method: i32, params: Vec<u8>) -> Result<Vec<u8>> {
        if let Some(replacement) = self.next_scope.lock().unwrap().take() {
            *self.scope.lock().unwrap() = Some(replacement);
        }
        if method == ApiMethodId::ApiP2pMailboxpull as i32 {
            let request = P2pMailboxPullRequest::decode(params.as_slice()).unwrap();
            self.pulls.lock().unwrap().push(request);
            return Ok(P2pMailboxPullResponse {
                items: self.items.lock().unwrap().clone(),
                next_cursor: None,
            }
            .encode_to_vec());
        }
        assert_eq!(method, ApiMethodId::ApiP2pMailboxackdelete as i32);
        self.acks
            .lock()
            .unwrap()
            .push(P2pMailboxAckDeleteRequest::decode(params.as_slice()).unwrap());
        Ok(self.ack.lock().unwrap().encode_to_vec())
    }
}

/// Returns the confirmed identity reported by the authenticated link.
fn scope() -> EnvelopeSyncScope {
    EnvelopeSyncScope {
        app_id: APP,
        account_ref: format!("acct_{USER}"),
        device_ref: format!("dev_{DEVICE}"),
    }
}

/// Sets up a valid offline reply for one device, with opaque payload bytes.
fn item(id: &str) -> P2pMailboxItem {
    P2pMailboxItem {
        app_id: APP,
        sender_account_id: 31,
        sender_device_id: 32,
        target_account_id: USER,
        target_device_id: DEVICE,
        item_id: id.into(),
        encrypted_payload: vec![0, 77, 128, 255],
        payload_type: P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
        ..Default::default()
    }
}

#[tokio::test]
async fn should_pull_confirmed_device_items_without_ack_and_confirm_only_processed_ids() {
    let gateway = Arc::new(Gateway {
        scope: Mutex::new(Some(scope())),
        items: Mutex::new(vec![item("invite"), item("other")]),
        ack: Mutex::new(P2pMailboxAckDeleteResponse {
            deleted_item_ids: vec!["invite".into()],
            ..Default::default()
        }),
        ..Default::default()
    });
    let account = AccountSession::with_transport(USER, gateway.clone());
    let batch = account.pull_wire2_p2p_mailbox(2).await.unwrap();
    assert_eq!(batch.items(), &[item("invite"), item("other")]);
    assert_eq!(
        *gateway.pulls.lock().unwrap(),
        [P2pMailboxPullRequest {
            app_id: APP,
            account_id: USER,
            device_id: DEVICE,
            cursor: String::new(),
            limit: 2,
            include_call_state: true,
        }]
    );
    assert!(batch
        .acknowledge(&[])
        .await
        .unwrap()
        .deleted_item_ids
        .is_empty());
    for ids in [
        vec!["unseen".into()],
        vec!["invite".into(), "invite".into()],
    ] {
        assert!(batch.acknowledge(&ids).await.is_err());
    }
    assert!(gateway.acks.lock().unwrap().is_empty());
    let receipt = batch.acknowledge(&["invite".into()]).await.unwrap();
    assert_eq!(receipt.deleted_item_ids, ["invite"]);
    assert_eq!(gateway.acks.lock().unwrap()[0].item_ids, ["invite"]);
    *gateway.ack.lock().unwrap() = P2pMailboxAckDeleteResponse {
        missing_item_ids: vec!["invite".into()],
        ..Default::default()
    };
    assert_eq!(
        batch
            .acknowledge(&["invite".into()])
            .await
            .unwrap()
            .missing_item_ids,
        ["invite"]
    );
    *gateway.ack.lock().unwrap() = P2pMailboxAckDeleteResponse {
        deleted_item_ids: vec!["other".into()],
        ..Default::default()
    };
    assert!(batch.acknowledge(&["invite".into()]).await.is_err());
}

#[tokio::test]
async fn should_reject_wrong_scope_and_stale_pulls_or_confirmations() {
    let gateway = Arc::new(Gateway::default());
    let account = AccountSession::with_transport(USER, gateway.clone());
    assert!(matches!(
        account.pull_wire2_p2p_mailbox(10).await,
        Err(SdkError::Auth(_))
    ));
    let replacement = EnvelopeSyncScope {
        device_ref: "dev_44".into(),
        ..scope()
    };
    *gateway.scope.lock().unwrap() = Some(EnvelopeSyncScope {
        account_ref: "acct_11".into(),
        ..scope()
    });
    assert!(matches!(
        account.pull_wire2_p2p_mailbox(10).await,
        Err(SdkError::Auth(_))
    ));
    assert!(gateway.pulls.lock().unwrap().is_empty());
    *gateway.scope.lock().unwrap() = Some(scope());
    *gateway.next_scope.lock().unwrap() = Some(replacement.clone());
    assert!(matches!(
        account.pull_wire2_p2p_mailbox(10).await,
        Err(SdkError::Auth(_))
    ));
    *gateway.scope.lock().unwrap() = Some(scope());
    *gateway.items.lock().unwrap() = vec![item("invite")];
    let batch = account.pull_wire2_p2p_mailbox(10).await.unwrap();
    *gateway.scope.lock().unwrap() = Some(replacement);
    assert!(matches!(
        batch.acknowledge(&["invite".into()]).await,
        Err(SdkError::Auth(_))
    ));
    assert!(gateway.acks.lock().unwrap().is_empty());
}

#[tokio::test]
async fn should_reject_cross_device_and_duplicate_items_before_exposing_a_batch() {
    let gateway = Arc::new(Gateway {
        scope: Mutex::new(Some(scope())),
        ..Default::default()
    });
    let account = AccountSession::with_transport(USER, gateway.clone());
    for items in [
        vec![item("invite"), item("invite")],
        vec![P2pMailboxItem {
            target_device_id: 11,
            ..item("other-device")
        }],
        vec![P2pMailboxItem {
            app_id: 11,
            ..item("other-app")
        }],
        vec![P2pMailboxItem {
            target_account_id: 11,
            ..item("other-account")
        }],
    ] {
        *gateway.items.lock().unwrap() = items;
        assert!(matches!(
            account.pull_wire2_p2p_mailbox(10).await,
            Err(SdkError::SerializationError(_))
        ));
    }
    assert!(gateway.acks.lock().unwrap().is_empty());
}
