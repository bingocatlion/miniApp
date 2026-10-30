//! Seed a protocol device record (PostgreSQL protocol storage, or memory) and print a matching
//! WebSocket auth payload. Storage is selected by PROTOCOL_STORAGE_BACKEND /
//! PROTOCOL_STORAGE_POSTGRES_URL / DATABASE_URL (migration S2, Q8: redb removed).
//!
//! This is a test harness helper for service-process smoke tests. It does not
//! change production registration semantics.

use std::env;

use chrono::Utc;
use im_protocol::server::DeviceRecord;
use jsonwebtoken::{encode, EncodingKey, Header};
use mp_server::messaging::protocol_server::ProtocolServer;
use mp_server::messaging::protocol_storage::{build_protocol_storage, ProtocolStorageConfig};
use mp_server::services::auth::Claims;
use uuid::Uuid;

fn parse_i64_env(key: &str, default: i64) -> Result<i64, Box<dyn std::error::Error>> {
    match env::var(key) {
        Ok(raw) => Ok(raw.parse::<i64>()?),
        Err(_) => Ok(default),
    }
}

fn derive_protocol_user_id(user_id: Uuid) -> i64 {
    ProtocolServer::derive_protocol_user_id(user_id)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let jwt_secret = env::var("JWT_SECRET").unwrap_or_else(|_| "default-secret".to_string());
    let user_id = env::var("UAK_WS_AUTH_USER_ID")
        .ok()
        .and_then(|value| Uuid::parse_str(&value).ok())
        .unwrap_or_else(Uuid::new_v4);
    let protocol_user_id = env::var("UAK_WS_AUTH_PROTOCOL_USER_ID")
        .ok()
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or_else(|| derive_protocol_user_id(user_id));
    // wire2 (wire2-spec §11): the token's device id is derived from the device Noise static key, so the seed
    // owns that key (UAK_WS_AUTH_WIRE2_DEVICE_KEY, hex X25519 private key; random when unset) and prints it.
    let device_key: [u8; 32] = match env::var("UAK_WS_AUTH_WIRE2_DEVICE_KEY") {
        Ok(raw) => hex::decode(raw.trim())?
            .try_into()
            .map_err(|_| "UAK_WS_AUTH_WIRE2_DEVICE_KEY must be 32 bytes")?,
        Err(_) => rand::random(),
    };
    let device_id = im_protocol::wire2::device_id_for_static_key(
        &im_protocol::wire2::keys::x25519_public(&device_key),
    );
    let session_id = parse_i64_env("UAK_WS_AUTH_SESSION_ID", 3001)?;
    let app_id = parse_i64_env("UAK_WS_AUTH_APP_ID", 1)?;
    let now = Utc::now().timestamp();
    let expires_at = now + 24 * 3600;

    let storage = build_protocol_storage(&ProtocolStorageConfig::from_env())?;
    storage
        .inner()
        .store_device_record(DeviceRecord {
            device_id,
            symmetric_key: vec![7u8; 32],
            device_info: Some("backend-service-process-smoke-device".to_string()),
            user_id: Some(protocol_user_id),
            created_at: now,
            expires_at,
        })
        .await?;

    let tenant_id = env::var("UAK_WS_AUTH_TENANT_ID")
        .ok()
        .and_then(|value| Uuid::parse_str(&value).ok())
        .unwrap_or_else(Uuid::new_v4);
    let auth_session_id = Uuid::new_v4();
    let claims = Claims {
        sub: protocol_user_id.to_string(),
        tenant_id: tenant_id.to_string(),
        app_id,
        device_id,
        protocol_session_id: session_id,
        auth_session_id: auth_session_id.to_string(),
        exp: expires_at,
        iat: now,
        token_type: "access".to_string(),
    };
    let token = encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(jwt_secret.as_bytes()),
    )?;

    println!("user_id={}", user_id);
    println!("protocol_user_id={}", protocol_user_id);
    println!("device_id={}", device_id);
    println!("session_id={}", session_id);
    println!("app_id={}", app_id);
    println!("tenant_id={}", tenant_id);
    println!("auth_session_id={}", auth_session_id);
    println!("expires_at={}", expires_at);
    println!("token={}", token);
    println!("wire2_device_key={}", hex::encode(device_key));
    println!(
        "auth_json={{\"token\":\"{}\",\"wire2_device_key\":\"{}\",\"device_id\":{},\"session_id\":{},\"user_id\":{},\"protocol_user_id\":{},\"app_id\":{}}}",
        token,
        hex::encode(device_key),
        device_id,
        session_id,
        protocol_user_id,
        protocol_user_id,
        app_id
    );

    Ok(())
}
