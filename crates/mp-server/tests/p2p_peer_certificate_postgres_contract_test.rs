//! Real issuer, device proof, scoped database mappings and writes through the peer RPC registry.

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use diesel::{
    connection::SimpleConnection,
    r2d2::{ConnectionManager, Pool},
    Connection, PgConnection,
};
use ed25519_dalek::{Signer, SigningKey};
use im_protocol::{
    protocol::{
        ApiMethodId, P2pDevicePeer, P2pEndpointInfo, P2pPeerGetEndpointRequest,
        P2pPeerGetEndpointResponse, P2pPeerListRequest, P2pPeerListResponse,
        P2pPeerRegisterRequest, P2pPeerRegisterResponse,
    },
    rpc_context::RpcContext,
    wire2::control::error_code,
    ProtocolError,
};
use mp_kernel::{
    device_certificate::{
        DeviceCertificateClaims, DeviceCertificatePayload, SignedDeviceCertificate,
        DEVICE_CERTIFICATE_VERSION,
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
        p2p_peer_handlers::register_p2p_peer_handlers,
    },
    p2p::{
        peer::{DieselP2pPeerStore, P2pPeerService},
        peer_certificate::PostgresPeerRegistrationAuthority,
    },
    repository::diesel_impl::{
        device_certificate_keys::DeviceCertificateKeyRepository,
        device_key::{DeviceKeyRepository, DeviceScope},
    },
    worker::Clock,
};
use prost::Message;
use uuid::Uuid;

struct FixedClock(DateTime<Utc>);

impl Clock for FixedClock {
    /// Keeps signed and online status checks in the same deterministic window.
    fn now(&self) -> DateTime<Utc> {
        self.0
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
    let tenant = Uuid::now_v7();
    let host = Uuid::now_v7();
    let user = Uuid::now_v7();
    let device = Uuid::now_v7();
    let now = DateTime::from_timestamp(Utc::now().timestamp(), 0).unwrap();
    let role = format!("p2p_cert_{}", Uuid::new_v4().simple());
    let user_ref = PublicIdKind::EndUser.encode(user.as_u128());
    let device_signer = SigningKey::from_bytes(&[0x51; 32]);
    let device_public = hex::encode(device_signer.verifying_key().as_bytes());
    owner.batch_execute(&format!(
        "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
         GRANT ab_im_app TO {role};
         INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Peer proof','peer-proof.example');
         INSERT INTO mp_identity.host_app(id,tenant_id,host_ref,name,platforms,user_source) VALUES
            ('{host}','{tenant}','peer-proof-host','Peer proof',ARRAY['web'],'native');
         INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source)
            VALUES ('{user}','{tenant}','{user_ref}','native');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id)
            VALUES ('{device}','{tenant}','{host}',decode(repeat('02',32),'hex'),decode('{device_public}','hex'),'{user}');
         INSERT INTO ab_im.tenant_app_id_mappings(tenant_id,app_id,ab_app_id,environment)
            VALUES ('{tenant}',401,'{host}','production');
         INSERT INTO mp_im.user_map(mp_user_id,tenant_id,im_user_id) VALUES ('{user}','{tenant}',501);
         INSERT INTO ab_im.device_ids(device_id,created_at,updated_at,device_key_id) VALUES (601,0,0,'{device}');"
    )).unwrap();
    let signer = SigningKey::from_bytes(&[0x32; 32]);
    let kid = DeviceCertificateKeyRepository::activate(
        &mut owner,
        "fixture:im-peer",
        signer.verifying_key().as_bytes(),
        now,
    )
    .unwrap();
    let claims = DeviceCertificateClaims {
        version: DEVICE_CERTIFICATE_VERSION,
        serial: [0x48; 16],
        tenant_ref: PublicIdKind::Tenant.encode(tenant.as_u128()),
        host_ref: PublicIdKind::Host.encode(host.as_u128()),
        device_key_ref: PublicIdKind::DeviceKey.encode(device.as_u128()),
        user_ref,
        public_key: device_signer.verifying_key().to_bytes(),
        not_before: (now - Duration::seconds(5)).timestamp(),
        not_after: (now + Duration::minutes(5)).timestamp(),
        kid,
    };
    let certificate = sign_certificate(&signer, claims.clone()).encode().unwrap();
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
    let store = Arc::new(P2pPeerService::new(
        DieselP2pPeerStore::new(pool.clone()).unwrap(),
    ));
    let mut registry = MethodRegistry::new(
        Arc::new(RateLimiter::new(RateLimitConfig::default())),
        Arc::new(GatewayAuditLogger::new()),
    );
    register_p2p_peer_handlers(
        &mut registry,
        store,
        Some(Arc::new(PostgresPeerRegistrationAuthority::new(
            pool,
            Arc::new(FixedClock(now)),
        ))),
    );
    let register_method = ApiMethodId::ApiP2pPeerregister as i32;
    let list_method = ApiMethodId::ApiP2pPeerlist as i32;
    let get_endpoint_method = ApiMethodId::ApiP2pPeergetendpoint as i32;
    let context = |method_id, tenant: Uuid| {
        RpcContext::builder()
            .connection_id("platform-peer-fixture".into())
            .session_id(1)
            .device_id(601)
            .user_id(Some(501))
            .app_id(Some(401))
            .tenant_id(Some(tenant.to_string()))
            .request_id(1)
            .method_id(method_id)
            .build()
    };
    let endpoint = "bound-endpoint";
    let signature = device_signer.sign(endpoint.as_bytes()).to_bytes();
    let request = |device_cert, endpoint_sig: &[u8], app_id| {
        P2pPeerRegisterRequest {
            peer: Some(P2pDevicePeer {
                app_id,
                account_id: 501,
                device_id: 601,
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
    let other_device = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            device_key_ref: PublicIdKind::DeviceKey.encode(Uuid::new_v4().as_u128()),
            ..claims.clone()
        },
    )
    .encode()
    .unwrap();
    let other_host = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            host_ref: PublicIdKind::Host.encode(Uuid::new_v4().as_u128()),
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
    let expired = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            not_after: (now - Duration::seconds(1)).timestamp(),
            ..claims.clone()
        },
    )
    .encode()
    .unwrap();
    let mut tampered = sign_certificate(&signer, claims.clone());
    tampered.signature[0] ^= 1;
    let denied = [
        (tenant, request(other_device, &signature, 401)),
        (tenant, request(other_host, &signature, 401)),
        (tenant, request(other_user, &signature, 401)),
        (tenant, request(expired, &signature, 401)),
        (tenant, request(tampered.encode().unwrap(), &signature, 401)),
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
    owner
        .batch_execute(&format!(
            "INSERT INTO mp_saas.tenant_settings(tenant_id,auth_policy)
         VALUES ('{tenant}','{{\"disabled_scopes\":[\"p2p\"]}}');",
        ))
        .unwrap();
    for (method, payload) in [
        (register_method, request(certificate, &signature, 401)),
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
    owner
        .batch_execute(&format!(
            "DELETE FROM mp_saas.tenant_settings WHERE tenant_id='{tenant}'"
        ))
        .unwrap();
    assert_eq!(list().len(), 1);
    assert!(DeviceKeyRepository::revoke(
        &mut owner,
        DeviceScope {
            tenant_id: tenant,
            host_app_id: host
        },
        device,
        now,
    )
    .unwrap());
    let revoked = sign_certificate(
        &signer,
        DeviceCertificateClaims {
            serial: [0x49; 16],
            ..claims
        },
    )
    .encode()
    .unwrap();
    let result = registry.handle_request(
        &context(register_method, tenant),
        register_method,
        &request(revoked, &signature, 401),
    );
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
    assert_eq!(list().len(), 1);
}
