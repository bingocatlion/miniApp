#![cfg(all(feature = "p2p", not(target_arch = "wasm32")))]

use async_trait::async_trait;
use im_protocol::protocol::{
    ApiMethodId, P2pCallGetIceServersRequest, P2pCallGetIceServersResponse,
};
use mp_sdk_core::errors::{Result, SdkError};
use mp_sdk_core::group_channel_session::{AccountSession, SessionRpcTransport};
use mp_sdk_core::wire2_config::EnvelopeSyncScope;
use prost::Message;
use std::sync::{Arc, Mutex};

const APP_ID: i64 = 91;
const USER_ID: i64 = 9_007_199_254_740_993;
const EXPIRES_AT: i64 = 4_102_444_800_000;

/// Provides the RPC boundary and models a change of the confirmed device during the request.
struct Gateway {
    scope: Mutex<Option<EnvelopeSyncScope>>,
    after_request: Option<EnvelopeSyncScope>,
    reply: Result<P2pCallGetIceServersResponse>,
    requests: Mutex<Vec<(i32, P2pCallGetIceServersRequest)>>,
}

#[async_trait(?Send)]
impl SessionRpcTransport for Gateway {
    fn envelope_sync_scope(&self) -> Option<EnvelopeSyncScope> {
        self.scope.lock().unwrap().clone()
    }

    async fn call(&self, _: i32, _: Vec<u8>) -> Result<i64> {
        panic!("the TURN grant requires the authenticated RPC response")
    }

    async fn call_with_response(&self, method: i32, payload: Vec<u8>) -> Result<Vec<u8>> {
        self.requests.lock().unwrap().push((
            method,
            P2pCallGetIceServersRequest::decode(payload.as_slice()).unwrap(),
        ));
        if let Some(scope) = &self.after_request {
            *self.scope.lock().unwrap() = Some(scope.clone());
        }
        self.reply.clone().map(|reply| reply.encode_to_vec())
    }
}

/// Supplies a confirmed Wire2 identity matching the account session.
fn scope() -> EnvelopeSyncScope {
    EnvelopeSyncScope {
        app_id: APP_ID,
        account_ref: format!("acct_{USER_ID}"),
        device_ref: "dev_confirmed".into(),
    }
}

/// Returns the policy fixture with both STUN and configured TURN entries.
fn reply() -> P2pCallGetIceServersResponse {
    P2pCallGetIceServersResponse {
        stun_urls: vec!["stun:direct.test:3478".into()],
        turn_urls: vec!["turns:relay.test:5349?transport=tcp".into()],
        turn_username: "relay-user".into(),
        turn_credential: "fixture-credential".into(),
        expires_at: EXPIRES_AT,
    }
}

#[tokio::test]
async fn should_never_request_a_grant_for_an_unconfirmed_or_mismatched_account() {
    for confirmed in [
        None,
        Some(EnvelopeSyncScope {
            account_ref: "acct_44".into(),
            ..scope()
        }),
        Some(EnvelopeSyncScope {
            device_ref: String::new(),
            ..scope()
        }),
    ] {
        let gateway = Arc::new(Gateway {
            scope: Mutex::new(confirmed),
            after_request: None,
            reply: Ok(reply()),
            requests: Mutex::default(),
        });
        let account = AccountSession::with_transport(USER_ID, gateway.clone());

        assert!(matches!(
            account.get_wire2_turn_grant().await,
            Err(SdkError::Auth(message)) if message == "TURN requires a confirmed Wire2 device"
        ));
        assert!(gateway.requests.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn should_discard_the_grant_when_the_device_changes_during_the_rpc() {
    let gateway = Arc::new(Gateway {
        scope: Mutex::new(Some(scope())),
        after_request: Some(EnvelopeSyncScope {
            device_ref: "dev_replacement".into(),
            ..scope()
        }),
        reply: Ok(reply()),
        requests: Mutex::default(),
    });
    let account = AccountSession::with_transport(USER_ID, gateway.clone());

    assert!(matches!(
        account.get_wire2_turn_grant().await,
        Err(SdkError::Auth(message)) if message == "confirmed Wire2 device changed during TURN grant request"
    ));
    assert_eq!(gateway.requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn should_reject_missing_credentials_and_unusable_expirations() {
    for (response, configuration_error) in [
        (
            P2pCallGetIceServersResponse {
                turn_urls: vec![],
                ..reply()
            },
            true,
        ),
        (
            P2pCallGetIceServersResponse {
                turn_username: " ".into(),
                ..reply()
            },
            true,
        ),
        (
            P2pCallGetIceServersResponse {
                turn_credential: " ".into(),
                ..reply()
            },
            true,
        ),
        (
            P2pCallGetIceServersResponse {
                expires_at: 1,
                ..reply()
            },
            false,
        ),
        (
            P2pCallGetIceServersResponse {
                expires_at: 9_007_199_254_740_992,
                ..reply()
            },
            false,
        ),
    ] {
        let gateway = Arc::new(Gateway {
            scope: Mutex::new(Some(scope())),
            after_request: None,
            reply: Ok(response),
            requests: Mutex::default(),
        });
        let error = AccountSession::with_transport(USER_ID, gateway)
            .get_wire2_turn_grant()
            .await
            .err();
        if configuration_error {
            assert!(
                matches!(error, Some(SdkError::Config(message)) if message == "a TURN relay is not configured")
            );
        } else {
            assert!(
                matches!(error, Some(SdkError::Serialization(message)) if message == "TURN grant has an invalid expiration")
            );
        }
    }
}

#[tokio::test]
async fn should_request_only_the_confirmed_account_turn_grant_and_omit_stun() {
    let gateway = Arc::new(Gateway {
        scope: Mutex::new(Some(scope())),
        after_request: None,
        reply: Ok(reply()),
        requests: Mutex::default(),
    });
    let account = AccountSession::with_transport(USER_ID, gateway.clone());

    let grant = account.get_wire2_turn_grant().await.unwrap();

    assert_eq!(
        *gateway.requests.lock().unwrap(),
        vec![(
            ApiMethodId::ApiP2pCallgeticeservers as i32,
            P2pCallGetIceServersRequest {
                app_id: APP_ID,
                account_id: USER_ID
            },
        )]
    );
    assert_eq!(
        serde_json::to_value(grant).unwrap(),
        serde_json::json!({
            "turnUrls": ["turns:relay.test:5349?transport=tcp"],
            "turnUsername": "relay-user",
            "turnCredential": "fixture-credential",
            "expiresAt": EXPIRES_AT,
        })
    );
}

#[tokio::test]
async fn should_reject_gateway_stun_misconfigured_as_a_turn_url() {
    let gateway = Arc::new(Gateway {
        scope: Mutex::new(Some(scope())),
        after_request: None,
        reply: Ok(P2pCallGetIceServersResponse {
            turn_urls: vec![
                "turn:relay.test:3478".into(),
                "stun:direct.test:3478".into(),
            ],
            ..reply()
        }),
        requests: Mutex::default(),
    });
    let account = AccountSession::with_transport(USER_ID, gateway);

    assert!(matches!(
        account.get_wire2_turn_grant().await,
        Err(SdkError::Config(message)) if message == "a TURN relay is not configured"
    ));
}
