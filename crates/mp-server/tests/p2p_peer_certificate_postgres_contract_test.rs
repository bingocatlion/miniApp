//! Real issuer, device proof, scoped database mappings and writes through the peer RPC registry.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::{
    atomic::{AtomicI64, Ordering},
    Arc,
};

use chrono::{DateTime, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    sql_types::Bool,
    Connection, PgConnection, QueryableByName, RunQueryDsl,
};
use ed25519_dalek::{Signer, SigningKey};
use im_protocol::{
    protocol::{
        uk_update, uk_updates, ApiMethodId, P2pCallSendSignalRequest, P2pCallSendSignalResponse,
        P2pCallSignal, P2pCallSignalTypeValue, P2pDevicePeer, P2pEndpointInfo,
        P2pMailboxGetStateRequest, P2pMailboxGetStateResponse, P2pMailboxItem,
        P2pMailboxPutBatchRequest, P2pMailboxPutBatchResponse, P2pPeerGetEndpointRequest,
        P2pPeerGetEndpointResponse, P2pPeerListRequest, P2pPeerListResponse,
        P2pPeerRegisterRequest, P2pPeerRegisterResponse, P2pRouteValue,
    },
    rpc_context::RpcContext,
    wire2::{control::error_code, uk},
    ProtocolError,
};
use mp_kernel::{
    device_certificate::{
        DeviceCertificateClaims, DeviceCertificatePayload, DeviceCertificateVerificationError,
        SignedDeviceCertificate,
    },
    ids::PublicIdKind,
};
use mp_server::{
    messaging::{
        gateway::{
            audit::GatewayAuditLogger,
            method_registry::MethodRegistry,
            rate_limiter::{RateLimitConfig, RateLimiter},
        },
        p2p_call_handlers::register_p2p_call_handlers_with_authority,
        p2p_mailbox_handlers::register_p2p_mailbox_handlers,
        p2p_peer_handlers::register_p2p_peer_handlers,
    },
    p2p::{
        call::{P2pCallIceServerConfig, P2pCallService},
        mailbox::{DieselP2pMailboxStore, P2pMailboxService},
        peer::{DieselP2pPeerStore, P2pPeerService},
        peer_certificate::PostgresPeerRegistrationAuthority,
        peer_revocation::{recent_revocations_for_app, P2pPeerRevocationWorker},
    },
    repository::diesel_impl::{
        device_certificate_keys::DeviceCertificateKeyRepository,
        device_key::{DeviceKeyRepository, DeviceScope},
    },
    roles::RoleSet,
    worker::{start_for_roles, Clock, Worker},
};
use prost::Message;
use serde::Deserialize;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct AdjustableClock(AtomicI64);

impl Clock for AdjustableClock {
    /// Keeps signed and online status checks in the same deterministic window.
    fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp(self.0.load(Ordering::SeqCst), 0).unwrap()
    }
}

#[derive(QueryableByName)]
struct SenderLockProbe {
    #[diesel(sql_type = Bool)]
    waiting: bool,
}

#[derive(QueryableByName)]
struct PeerCleanupState {
    #[diesel(sql_type = Bool)]
    revoked_present: bool,
    #[diesel(sql_type = Bool)]
    active_present: bool,
    #[diesel(sql_type = Bool)]
    other_host_present: bool,
}

#[derive(QueryableByName)]
struct PeerExpiryEventProbe {
    #[diesel(sql_type = Bool)]
    recorded: bool,
}

/// Reads the precise physical peer rows after the worker's transaction commits.
fn peer_cleanup_state(conn: &mut PgConnection) -> PeerCleanupState {
    diesel::sql_query(
        "SELECT EXISTS(SELECT 1 FROM ab_im.p2p_peers WHERE app_id=401 AND device_id=601) AS revoked_present,
                EXISTS(SELECT 1 FROM ab_im.p2p_peers WHERE app_id=401 AND device_id=603) AS active_present,
                EXISTS(SELECT 1 FROM ab_im.p2p_peers WHERE app_id=402 AND device_id=601) AS other_host_present",
    )
    .get_result(conn)
    .unwrap()
}

/// Waits for the in-flight mailbox authorization to reach the device row lock.
fn waiting_for_revocation(conn: &mut PgConnection) -> bool {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let query = diesel::sql_query(
            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity WHERE datname = current_database()
               AND wait_event_type = 'Lock' AND query LIKE 'SELECT mp_im.authorize_mailbox_sender%') AS waiting",
        );
        if query.get_result::<SenderLockProbe>(conn).unwrap().waiting {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[derive(Deserialize)]
struct CertificateVectors {
    verify_at: i64,
    issuer_public_key_hex: String,
    tenant_ref: String,
    host_ref: String,
    endpoint_id: String,
    endpoint_signature_hex: String,
    certificates: CertificateCases,
}

#[derive(Deserialize)]
struct CertificateCases {
    valid: String,
    expired: String,
    cross_host: String,
    tampered: String,
}

/// Loads the four public certificates shared by F3 and P2P consumers.
fn shared_certificate_vectors() -> CertificateVectors {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../docs/contracts/fixtures/device-certificate-vectors.json");
    let body = std::fs::read_to_string(path).expect("shared device certificate fixture");
    serde_json::from_str(&body).expect("parse device certificate fixture")
}

/// Schedules revoked peer cleanup on worker processes only.
#[test]
fn should_schedule_revoked_peer_cleanup() {
    let worker = RoleSet::parse("worker").unwrap();
    let api = RoleSet::parse("api").unwrap();
    assert!(worker.workers().contains("p2p_peer_revocation"));
    assert!(!api.workers().contains("p2p_peer_revocation"));
}

/// Confirms the fixture's signature, time, host scope and key possession through the public API.
#[test]
fn should_verify_the_shared_device_certificate_vectors() {
    use DeviceCertificateVerificationError::{Scope, Signature, Time};

    let vectors = shared_certificate_vectors();
    let public_key = hex::decode(vectors.issuer_public_key_hex)
        .unwrap()
        .try_into()
        .unwrap();
    let endpoint_signature = hex::decode(vectors.endpoint_signature_hex)
        .unwrap()
        .try_into()
        .unwrap();
    let valid = SignedDeviceCertificate::decode(&vectors.certificates.valid).unwrap();
    let verified = valid
        .verify(
            &public_key,
            &vectors.tenant_ref,
            &vectors.host_ref,
            vectors.verify_at,
        )
        .unwrap();
    verified
        .verify_possession(vectors.endpoint_id.as_bytes(), &endpoint_signature)
        .unwrap();

    for (encoded, expected) in [
        (vectors.certificates.expired, Time),
        (vectors.certificates.cross_host, Scope),
        (vectors.certificates.tampered, Signature),
    ] {
        let certificate = SignedDeviceCertificate::decode(&encoded).unwrap();
        assert_eq!(
            certificate
                .verify(
                    &public_key,
                    &vectors.tenant_ref,
                    &vectors.host_ref,
                    vectors.verify_at
                )
                .err(),
            Some(expected),
        );
    }
}

/// Signs canonical CBOR claims with the actual key published by the fixture issuer.
fn sign_certificate(
    signer: &SigningKey,
    claims: DeviceCertificateClaims,
) -> SignedDeviceCertificate {
    let payload = DeviceCertificatePayload::from_claims(claims).unwrap();
    let signature = signer.sign(&payload.signing_input()).to_bytes();
    SignedDeviceCertificate { payload, signature }
}

/// Authorizes the exact gateway tuple, rejects injected peer identities, and persists only valid proofs.
#[test]
fn should_require_live_platform_proof_before_writing_the_peer() {
    let url = pg_test_db::fresh_database_url("certified_im_peer");
    let mut owner = PgConnection::establish(&url).unwrap();
    let vectors = shared_certificate_vectors();
    let certificate = vectors.certificates.valid;
    let decoded = SignedDeviceCertificate::decode(&certificate).unwrap();
    let claims = decoded.payload.claims().clone();
    let tenant = Uuid::from_u128(PublicIdKind::Tenant.decode(&vectors.tenant_ref).unwrap());
    let host = Uuid::from_u128(PublicIdKind::Host.decode(&vectors.host_ref).unwrap());
    let user = Uuid::from_u128(PublicIdKind::EndUser.decode(&claims.user_ref).unwrap());
    let device = Uuid::from_u128(
        PublicIdKind::DeviceKey
            .decode(&claims.device_key_ref)
            .unwrap(),
    );
    let now = DateTime::from_timestamp(vectors.verify_at, 0).unwrap();
    let active_device = Uuid::new_v4();
    let role = format!("p2p_cert_{}", Uuid::new_v4().simple());
    let user_ref = &claims.user_ref;
    let device_public = hex::encode(claims.public_key);
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT ab_im_app TO {role};
         INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Peer proof','peer-proof.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source) VALUES
            ('{host}','{tenant}','peer-proof-host','Peer proof',ARRAY['web'],'native');
         INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source)
            VALUES ('{user}','{tenant}','{user_ref}','native');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id)
            VALUES ('{device}','{tenant}','{host}',decode(repeat('02',32),'hex'),decode('{device_public}','hex'),'{user}'),
                   ('{active_device}','{tenant}','{host}',decode(repeat('03',32),'hex'),decode('{device_public}','hex'),'{user}');
         INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
            VALUES ('{tenant}',401,'{host}','production');
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id) VALUES ('{user}','{tenant}',501);
         INSERT INTO ab_im.device_ids(device_id,created_at,updated_at,device_key_id) VALUES (601,0,0,'{device}'), (603,0,0,'{active_device}');"
    )).unwrap();
    let signer = SigningKey::from_bytes(&[0x32; 32]);
    let kid = DeviceCertificateKeyRepository::activate(
        &mut owner,
        "fixture:im-peer",
        signer.verifying_key().as_bytes(),
        now,
    )
    .unwrap();
    assert_eq!(kid, claims.kid);
    assert_eq!(
        hex::encode(signer.verifying_key().as_bytes()),
        vectors.issuer_public_key_hex
    );
    let mut restricted = reqwest::Url::parse(&url).unwrap();
    restricted.set_username(&role).unwrap();
    restricted.set_password(None).unwrap();
    let pool = Pool::builder()
        .max_size(3)
        .build(ConnectionManager::<PgConnection>::new(restricted.as_str()))
        .unwrap();
    assert!(pool
        .get()
        .unwrap()
        .batch_execute("SELECT kms_ref FROM mp_auth.signing_key")
        .is_err());
    assert!(pool
        .get()
        .unwrap()
        .batch_execute("SELECT mp_im.purge_revoked_p2p_peers(1)")
        .is_err());
    assert!(pool.get().unwrap().batch_execute(
        "SELECT mp_im.invalidate_p2p_peer_proof('00000000-0000-0000-0000-000000000001',401,501,601,'proof')",
    ).is_err());
    let store = Arc::new(P2pPeerService::new(
        DieselP2pPeerStore::new(pool.clone()).unwrap(),
    ));
    let app_pool = pool.clone();
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    let clock = Arc::new(AdjustableClock(AtomicI64::new(vectors.verify_at)));
    let mailbox = Arc::new(P2pMailboxService::new(
        DieselP2pMailboxStore::new(pool.clone())
            .unwrap()
            .with_clock(clock.clone()),
    ));
    let authority = Arc::new(PostgresPeerRegistrationAuthority::new(pool, clock.clone()));
    register_p2p_call_handlers_with_authority(
        &mut registry,
        Arc::new(P2pCallService::new(
            mailbox.clone(),
            P2pCallIceServerConfig::default(),
        )),
        Some(authority.clone()),
    );
    register_p2p_mailbox_handlers(&mut registry, mailbox);
    register_p2p_peer_handlers(&mut registry, store, Some(authority));
    let register_method = ApiMethodId::ApiP2pPeerregister as i32;
    let list_method = ApiMethodId::ApiP2pPeerlist as i32;
    let get_endpoint_method = ApiMethodId::ApiP2pPeergetendpoint as i32;
    let device_context = |method_id, tenant: Uuid, device_id| {
        RpcContext::builder()
            .connection_id("platform-peer-fixture".into())
            .session_id(1)
            .device_id(device_id)
            .user_id(Some(501))
            .app_id(Some(401))
            .tenant_id(Some(tenant.to_string()))
            .request_id(1)
            .method_id(method_id)
            .build()
    };
    let context = |method_id, tenant| device_context(method_id, tenant, 601);
    let put_method = ApiMethodId::ApiP2pMailboxputbatch as i32;
    let signal_method = ApiMethodId::ApiP2pCallsendsignal as i32;
    let send_signal = |call_id: &str, sender_device_id, target_device_id| {
        registry.handle_request(
            &device_context(signal_method, tenant, sender_device_id),
            signal_method,
            &P2pCallSendSignalRequest {
                signal: Some(P2pCallSignal {
                    call_id: call_id.into(),
                    app_id: 401,
                    sender_account_id: 501,
                    sender_device_id,
                    target_account_id: 501,
                    target_device_id,
                    signal_type: P2pCallSignalTypeValue::P2pCallSignalOffer as i32,
                    encrypted_signal: vec![1],
                    created_at: 0,
                }),
            }
            .encode_to_vec(),
        )
    };
    let result = send_signal("without-certificate", 601, 601);
    assert!(
        matches!(
            result,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ),
        "unregistered certificate: {result:?}"
    );
    let mailbox_put_with_payload = |item_id: &str, sender_tenant, payload_type| {
        registry.handle_request(
            &context(put_method, sender_tenant),
            put_method,
            &P2pMailboxPutBatchRequest {
                items: vec![P2pMailboxItem {
                    item_id: item_id.into(),
                    app_id: 401,
                    sender_account_id: 501,
                    sender_device_id: 601,
                    target_account_id: 501,
                    target_device_id: 601,
                    payload_type,
                    created_at: 10,
                    expires_at: 2_000_000_000_000,
                    encrypted_payload: vec![1],
                    ..Default::default()
                }],
            }
            .encode_to_vec(),
        )
    };
    let mailbox_put =
        |item_id: &str, sender_tenant| mailbox_put_with_payload(item_id, sender_tenant, 0);
    let bypass = mailbox_put_with_payload(
        "unverified-call",
        tenant,
        im_protocol::protocol::P2pPayloadTypeValue::P2pPayloadCallSignal as i32,
    );
    assert!(
        matches!(
            bypass,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ),
        "generic mailbox call signal: {bypass:?}"
    );
    let endpoint = vectors.endpoint_id.as_str();
    let signature = hex::decode(vectors.endpoint_signature_hex).unwrap();
    let register_device = |device_cert, endpoint_sig: &[u8], app_id, device_id| {
        P2pPeerRegisterRequest {
            peer: Some(P2pDevicePeer {
                app_id,
                account_id: 501,
                device_id,
                endpoint: Some(P2pEndpointInfo {
                    endpoint_id: endpoint.into(),
                    endpoint_ticket: "fixture-ticket".into(),
                    updated_at: i64::MAX,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ttl_seconds: 60,
            device_cert,
            endpoint_sig: endpoint_sig.to_vec(),
        }
        .encode_to_vec()
    };
    let request = |device_cert, endpoint_sig: &[u8], app_id| {
        register_device(device_cert, endpoint_sig, app_id, 601)
    };
    let other_device = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            device_key_ref: PublicIdKind::DeviceKey.encode(Uuid::new_v4().as_u128()),
            ..claims.clone()
        },
    )
    .encode()
    .unwrap();
    let other_user = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            user_ref: PublicIdKind::EndUser.encode(Uuid::new_v4().as_u128()),
            ..claims.clone()
        },
    )
    .encode()
    .unwrap();
    let denied = [
        (tenant, request(other_device, &signature, 401)),
        (
            tenant,
            request(vectors.certificates.cross_host, &signature, 401),
        ),
        (tenant, request(other_user, &signature, 401)),
        (
            tenant,
            request(vectors.certificates.expired, &signature, 401),
        ),
        (
            tenant,
            request(vectors.certificates.tampered, &signature, 401),
        ),
        (tenant, request(certificate.clone(), &[0x11; 64], 401)),
        (tenant, request(certificate.clone(), &signature, 402)),
        (
            Uuid::new_v4(),
            request(certificate.clone(), &signature, 401),
        ),
    ];
    for (tenant, body) in denied {
        let result =
            registry.handle_request(&context(register_method, tenant), register_method, &body);
        assert!(
            matches!(
                result,
                Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    ..
                })
            ),
            "{result:?}"
        );
    }
    let list = || {
        let request = P2pPeerListRequest {
            app_id: 401,
            account_id: 0,
            online_only: true,
        }
        .encode_to_vec();
        let bytes = registry
            .handle_request(&context(list_method, tenant), list_method, &request)
            .unwrap();
        P2pPeerListResponse::decode(bytes.as_slice()).unwrap().peers
    };
    owner
        .batch_execute(
            "INSERT INTO ab_im.p2p_peers (
           app_id, account_id, device_id, endpoint_id, endpoint_ticket, relay_url,
           device_name, platform, updated_at, expires_at
         ) VALUES (401,502,602,'expired-fixture','fixture-ticket','','','',0,1)",
        )
        .unwrap();
    assert!(list().is_empty());
    let response = registry
        .handle_request(
            &context(get_endpoint_method, tenant),
            get_endpoint_method,
            &P2pPeerGetEndpointRequest {
                app_id: 401,
                account_id: 502,
                device_id: 602,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let expired_peer = P2pPeerGetEndpointResponse::decode(response.as_slice()).unwrap();
    assert!(!expired_peer.online);
    assert!(expired_peer.endpoint.is_none());
    let result = registry
        .handle_request(
            &context(register_method, tenant),
            register_method,
            &request(certificate.clone(), &signature, 401),
        )
        .unwrap();
    let response = P2pPeerRegisterResponse::decode(result.as_slice()).unwrap();
    assert!(response.success);
    let registered = list();
    assert_eq!(registered.len(), 1);
    assert!(registered[0].same_user);
    assert_eq!(
        registered[0].endpoint.as_ref().unwrap().endpoint_id,
        endpoint
    );
    assert!(matches!(
        send_signal("target-without-certificate", 601, 603),
        Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            ..
        })
    ));
    let second_certificate = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            serial: [0x61; 16],
            device_key_ref: PublicIdKind::DeviceKey.encode(active_device.as_u128()),
            not_after: claims.not_after - 1,
            ..claims.clone()
        },
    )
    .encode()
    .unwrap();
    registry
        .handle_request(
            &device_context(register_method, tenant, 603),
            register_method,
            &register_device(second_certificate, &signature, 401, 603),
        )
        .unwrap();
    owner
        .batch_execute("UPDATE ab_im.p2p_peers SET expires_at = 1 WHERE device_id = 603")
        .unwrap();
    let offline_bytes = send_signal("certified-offline", 601, 603).unwrap();
    let offline = P2pCallSendSignalResponse::decode(offline_bytes.as_slice()).unwrap();
    assert_eq!(
        offline.ack.unwrap().route,
        P2pRouteValue::P2pRouteMailbox as i32
    );
    clock.0.store(claims.not_after, Ordering::SeqCst);
    let expired_target = send_signal("expired-certificate", 601, 603);
    assert!(
        matches!(
            expired_target,
            Err(ProtocolError::RpcError {
                code: error_code::PERMISSION_DENIED,
                ..
            })
        ),
        "{expired_target:?}"
    );
    clock.0.store(vectors.verify_at, Ordering::SeqCst);
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_settings(tenant_id,auth_policy)
         VALUES ('{tenant}','{{\"disabled_scopes\":[\"p2p\"]}}');",
        ))
        .unwrap();
    for (method, payload) in [
        (
            register_method,
            request(certificate.clone(), &signature, 401),
        ),
        (
            list_method,
            P2pPeerListRequest {
                app_id: 401,
                account_id: 501,
                online_only: true,
            }
            .encode_to_vec(),
        ),
        (
            get_endpoint_method,
            P2pPeerGetEndpointRequest {
                app_id: 401,
                account_id: 501,
                device_id: 601,
            }
            .encode_to_vec(),
        ),
    ] {
        let declined = registry.handle_request(&context(method, tenant), method, &payload);
        assert!(
            matches!(
                declined,
                Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    ..
                })
            ),
            "{declined:?}"
        );
    }
    for denied in [
        mailbox_put("disabled-p2p", tenant),
        mailbox_put("wrong-tenant", Uuid::new_v4()),
    ] {
        assert!(
            matches!(
                denied,
                Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    ..
                })
            ),
            "{denied:?}"
        );
    }
    owner
        .batch_execute(&format!(
            "DELETE FROM mp_saas.tenant_settings WHERE tenant_id='{tenant}'"
        ))
        .unwrap();
    assert_eq!(list().len(), 1);
    let delivered = mailbox_put("active-device", tenant).unwrap();
    assert!(
        P2pMailboxPutBatchResponse::decode(delivered.as_slice())
            .unwrap()
            .success
    );
    let mut observer = PgConnection::establish(&url).unwrap();
    let concurrent = std::thread::scope(|scope| {
        let (attempt, blocked) = owner
            .transaction::<_, diesel::result::Error, _>(|conn| {
                assert!(DeviceKeyRepository::revoke(
                    conn,
                    DeviceScope {
                        tenant_id: tenant,
                        host_app_id: host
                    },
                    device,
                    now,
                )
                .unwrap());
                let attempt = scope.spawn(|| mailbox_put("concurrent-revocation", tenant));
                Ok((attempt, waiting_for_revocation(&mut observer)))
            })
            .unwrap();
        let outcome = attempt.join().unwrap();
        assert!(
            blocked,
            "mailbox authorization should wait on the device revoke: {outcome:?}"
        );
        outcome
    });
    for denied in [concurrent, mailbox_put("revoked-device", tenant)] {
        assert!(
            matches!(
                denied,
                Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    ..
                })
            ),
            "{denied:?}"
        );
    }
    let state_method = ApiMethodId::ApiP2pMailboxgetstate as i32;
    let state_bytes = registry
        .handle_request(
            &context(state_method, tenant),
            state_method,
            &P2pMailboxGetStateRequest {
                app_id: 401,
                account_id: 501,
                device_id: 601,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let state = P2pMailboxGetStateResponse::decode(state_bytes.as_slice())
        .unwrap()
        .state
        .unwrap();
    assert_eq!(state.pending_count, 1);
    assert!(matches!(
        send_signal("revoked-certificate", 601, 603),
        Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            ..
        })
    ));
    assert!(matches!(
        send_signal("revoked-target-certificate", 603, 601),
        Err(ProtocolError::RpcError {
            code: error_code::PERMISSION_DENIED,
            ..
        })
    ));
    let revoked = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            serial: [0x49; 16],
            ..claims
        },
    )
    .encode()
    .unwrap();
    for (proof_case, encoded) in [
        ("cached valid proof", certificate),
        ("fresh proof", revoked),
    ] {
        let result = registry.handle_request(
            &context(register_method, tenant),
            register_method,
            &request(encoded, &signature, 401),
        );
        assert!(
            matches!(
                result,
                Err(ProtocolError::RpcError {
                    code: error_code::PERMISSION_DENIED,
                    ..
                })
            ),
            "{proof_case}: {result:?}"
        );
    }
    assert_eq!(list().len(), 1);

    let other_host = Uuid::new_v4();
    let worker_login = format!("p2p_cleanup_{}", Uuid::now_v7().simple());
    owner.batch_execute(&format!(
        "INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source)
           VALUES ('{other_host}','{tenant}','other-peer-host','Other host',ARRAY['web'],'native');
         INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
           VALUES ('{tenant}',402,'{other_host}','production');
         UPDATE ab_im.p2p_peers SET expires_at = 9223372036854775807 WHERE device_id = 603;
         INSERT INTO ab_im.p2p_peers (app_id,account_id,device_id,endpoint_id,endpoint_ticket,relay_url,
            device_name,platform,updated_at,expires_at)
           VALUES (402,501,601,'other-host','fixture-ticket','','','',0,9223372036854775807);
         INSERT INTO ab_im.p2p_peer_revocation_events (tenant_id,app_id,account_id,device_id,created_at)
           VALUES ('{tenant}',401,501,999, now() - interval '10 minutes');
         CREATE ROLE {worker_login} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT mp_platform_app TO {worker_login};
         GRANT ab_im_worker TO {worker_login} WITH INHERIT FALSE, SET TRUE;"
    )).unwrap();
    assert!(peer_cleanup_state(&mut owner).revoked_present);
    let mut worker_url = url::Url::parse(&url).unwrap();
    worker_url.set_username(&worker_login).unwrap();
    worker_url.set_password(None).unwrap();
    let worker_pool = Pool::builder()
        .max_size(2)
        .build(ConnectionManager::<PgConnection>::new(worker_url.as_str()))
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let cleaned = runtime.block_on(async {
        let worker: Arc<dyn Worker> = Arc::new(P2pPeerRevocationWorker::with_clock(clock.clone()));
        assert_eq!(worker.interval(), Duration::from_secs(30));
        let shutdown = CancellationToken::new();
        let tasks = start_for_roles(
            &RoleSet::parse("worker").unwrap(),
            &[worker],
            worker_pool,
            shutdown.clone(),
        );
        assert_eq!(tasks.len(), 1);
        let result = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let state = peer_cleanup_state(&mut owner);
                if !state.revoked_present {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await;
        shutdown.cancel();
        for task in tasks {
            task.await.unwrap();
        }
        result.expect("the scheduled worker removed the revoked peer")
    });
    assert!(cleaned.active_present && cleaned.other_host_present);
    let event = diesel::sql_query(
        "SELECT EXISTS(SELECT 1 FROM ab_im.p2p_peer_revocation_events
                      WHERE app_id=401 AND account_id=501 AND device_id=601)
               AND NOT EXISTS(SELECT 1 FROM ab_im.p2p_peer_revocation_events WHERE device_id=999) AS recorded",
    )
    .get_result::<PeerExpiryEventProbe>(&mut owner)
    .expect("worker must persist the scoped invalidation when it deletes the peer");
    assert!(event.recorded);
    let isolated = diesel::sql_query(
        "SELECT NOT EXISTS(SELECT 1 FROM ab_im.p2p_peer_revocation_events)
            AND NOT has_table_privilege('ab_im.p2p_peer_revocation_events','INSERT, UPDATE, DELETE') AS recorded",
    )
    .get_result::<PeerExpiryEventProbe>(&mut app_pool.get().unwrap())
    .unwrap();
    assert!(isolated.recorded);
    runtime.block_on(async {
        let events = recent_revocations_for_app(&app_pool, 401, 0).await.unwrap();
        assert_eq!(events.len(), 1);
        let event = &events[0];
        let replay = recent_revocations_for_app(&app_pool, 401, 0).await.unwrap();
        assert_eq!(replay[0].id, event.id);
        assert!(recent_revocations_for_app(&app_pool, 401, event.id)
            .await
            .unwrap()
            .is_empty());
        assert!(recent_revocations_for_app(&app_pool, 402, 0)
            .await
            .unwrap()
            .is_empty());
        let wire = uk::push_bytes(&event.update_for(502)).unwrap();
        let message = uk::decode_serialized_push(&wire).unwrap();
        let decoded = uk::decode_push(&message).unwrap();
        let Some(uk_updates::Kind::UpdateShort(update)) = decoded.kind else {
            panic!("expected a short P2P update");
        };
        let Some(uk_update::Kind::UpdateP2pPeerExpired(expired)) = update.update.unwrap().kind
        else {
            panic!("expected a P2P expiration update");
        };
        let peer = expired.peer.unwrap();
        assert_eq!(expired.reason, "device_revoked");
        assert_eq!(
            (peer.app_id, peer.account_id, peer.device_id),
            (401, 501, 601)
        );
        assert!(peer.endpoint.is_none() && !peer.same_user);
    });
    assert_eq!(
        list().iter().map(|peer| peer.device_id).collect::<Vec<_>>(),
        vec![603]
    );
}
