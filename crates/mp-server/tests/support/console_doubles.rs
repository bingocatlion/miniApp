//! Test doubles for the console chain (`mp_server::surfaces::console`).
//!
//! Shared by several test crates; each uses a subset.
#![allow(dead_code)]

use futures_util::future::LocalBoxFuture;
use mp_server::errors::ErrorCode;
use mp_server::services::auth::console::Audience;
use mp_server::surfaces::console::{
    ConsolePrincipal, ConsoleTokenVerifier, PermissionChecker, TenantDirectory, TenantInfo,
};
use mp_server::surfaces::{ConsoleDeps, SurfaceChains};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use uuid::Uuid;

/// Tenant every non-operator test user belongs to.
pub const TENANT: Uuid = Uuid::from_u128(0x0192_f3a4_5b6c_7d8e_9f00_1122_3344_5566);
/// System tenant (platform operators).
pub const SYSTEM: Uuid = Uuid::nil();

/// Token → principal table.
pub struct TokenTable(pub HashMap<&'static str, ConsolePrincipal>);

impl ConsoleTokenVerifier for TokenTable {
    fn verify(
        &self,
        _audience: Audience,
        token: &str,
    ) -> LocalBoxFuture<'static, Result<ConsolePrincipal, ErrorCode>> {
        let found = self.0.get(token).cloned().ok_or(ErrorCode::TokenInvalid);
        Box::pin(async move { found })
    }
}

/// Fixed tenant directory.
pub struct Tenants(pub HashMap<Uuid, &'static str>);

impl TenantDirectory for Tenants {
    fn lookup(&self, tenant_id: Uuid) -> LocalBoxFuture<'static, Result<TenantInfo, ErrorCode>> {
        let found = self
            .0
            .get(&tenant_id)
            .map(|status| TenantInfo {
                tenant_id,
                status: status.to_string(),
                default_locale: Some("en-US".into()),
                rate_limit_rpm: 600,
            })
            .ok_or(ErrorCode::TenantNotFound);
        Box::pin(async move { found })
    }
}

/// Allows the listed `(sub, dom, obj)` triples and records every decision.
#[derive(Default)]
pub struct RecordingChecker {
    pub allow: HashSet<(String, String, String)>,
    pub calls: Mutex<Vec<(String, String, String, String)>>,
}

impl RecordingChecker {
    pub fn calls(&self) -> Vec<(String, String, String, String)> {
        self.calls.lock().unwrap().clone()
    }
}

impl PermissionChecker for RecordingChecker {
    fn allowed(
        &self,
        sub: String,
        dom: String,
        obj: &'static str,
        act: &'static str,
    ) -> LocalBoxFuture<'static, Result<bool, ErrorCode>> {
        let ok = self
            .allow
            .contains(&(sub.clone(), dom.clone(), obj.to_string()));
        self.calls
            .lock()
            .unwrap()
            .push((sub, dom, obj.to_string(), act.to_string()));
        Box::pin(async move { Ok(ok) })
    }
}

fn principal(user_id: i64, tenant_id: Uuid, aud: &str) -> ConsolePrincipal {
    ConsolePrincipal {
        user_id,
        tenant_id,
        aud: aud.to_string(),
        mfa_restricted: false,
        identity: None,
        locale: None,
    }
}

/// Tokens: `tenant-admin` (user 1), `tenant-auditor` (user 2), `dev-user` (aud mp-dev),
/// `operator` (system tenant, aud mp-ops), `suspended` (user 4 in a suspended tenant).
pub fn chains(checker: Arc<RecordingChecker>) -> SurfaceChains {
    let suspended = Uuid::from_u128(7);
    let tokens = TokenTable(HashMap::from([
        ("tenant-admin", principal(1, TENANT, "mp-tenant")),
        ("tenant-auditor", principal(2, TENANT, "mp-tenant")),
        ("dev-user", principal(3, TENANT, "mp-dev")),
        ("operator", principal(9, SYSTEM, "mp-ops")),
        ("suspended", principal(4, suspended, "mp-tenant")),
    ]));
    SurfaceChains {
        console: ConsoleDeps {
            verifier: Arc::new(tokens),
            tenants: Arc::new(Tenants(HashMap::from([
                (TENANT, "active"),
                (suspended, "suspended"),
            ]))),
            permissions: checker,
        },
        features: mp_server::surfaces::disabled::FeatureSwitches::all_off(),
        idempotency: None,
    }
}
