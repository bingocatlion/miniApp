//! Build / contract version and the SDK version gate (`api-conventions.md` §8, `http-surface` spec
//! 「SDK 版本门与契约版本」).
//!
//! - `GET /api/v1/version` → `{build, contract_release_id, min_sdk_version}`; the release id is
//!   embedded by `build.rs` and always ends with the `contract_hash` of the `catalog.json` used for
//!   the build.
//! - [`SdkVersionGate`]: a request whose `X-SDK-Version` is older than `MIN_SDK_VERSION` gets HTTP
//!   426 / 1006 with `details.min_sdk_version`. Requests without the header (consoles, servers) pass.

use crate::errors::{ErrorCode, JsonApiError};
use actix_web::{
    body::EitherBody,
    dev::{forward_ready, Service, ServiceRequest, ServiceResponse, Transform},
    web, Error, HttpResponse, ResponseError,
};
use futures_util::future::LocalBoxFuture;
use std::future::{ready, Ready};
use std::rc::Rc;

/// `<git sha12>-<contract_hash>` for release builds, `dev-<contract_hash>` locally.
pub const CONTRACT_RELEASE_ID: &str = env!("MP_CONTRACT_RELEASE_ID");
/// `contract_hash` of the `docs/contracts/catalog.json` used for this build.
pub const CONTRACT_HASH: &str = env!("MP_CONTRACT_HASH");
/// Server build version (`MP_BUILD`, CalVer in release builds; crate version locally).
pub const BUILD: &str = env!("MP_BUILD");
/// Default of `MIN_SDK_VERSION` (`_conventions/ids-time-config.md`).
pub const DEFAULT_MIN_SDK_VERSION: &str = "0.1.0";

/// Semantic version core `major.minor.patch`; pre-release and build suffixes are ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SdkVersion(pub u64, pub u64, pub u64);

impl SdkVersion {
    /// Parses `1.2.3`, `1.2.3-beta.1` or `v1.2.3`; `None` when malformed.
    pub fn parse(raw: &str) -> Option<Self> {
        let core = raw.trim().trim_start_matches('v');
        let core = core.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let v = SdkVersion(
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
            parts.next()?.parse().ok()?,
        );
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for SdkVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// `MIN_SDK_VERSION` from the environment, or the default when unset or malformed.
pub fn min_sdk_version_from_env() -> SdkVersion {
    let raw = std::env::var("MIN_SDK_VERSION").unwrap_or_else(|_| DEFAULT_MIN_SDK_VERSION.into());
    SdkVersion::parse(&raw).unwrap_or_else(|| {
        tracing::warn!(%raw, "MIN_SDK_VERSION is not a semantic version, using default");
        SdkVersion::parse(DEFAULT_MIN_SDK_VERSION).expect("default parses")
    })
}

/// Body of `GET /api/v1/version`.
pub fn version_body(min_sdk: SdkVersion) -> serde_json::Value {
    serde_json::json!({
        "build": BUILD,
        "contract_release_id": CONTRACT_RELEASE_ID,
        "min_sdk_version": min_sdk.to_string(),
    })
}

/// Registers `GET /api/v1/version` (health surface: no auth, no envelope).
pub fn configure(cfg: &mut web::ServiceConfig, min_sdk: SdkVersion) {
    cfg.route(
        "/api/v1/version",
        web::get().to(move || async move { HttpResponse::Ok().json(version_body(min_sdk)) }),
    );
}

/// Rejects requests from SDKs older than the minimum.
#[derive(Debug, Clone, Copy)]
pub struct SdkVersionGate {
    min: SdkVersion,
}

impl SdkVersionGate {
    pub fn new(min: SdkVersion) -> Self {
        Self { min }
    }
}

impl<S, B> Transform<S, ServiceRequest> for SdkVersionGate
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = SdkVersionGateService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(SdkVersionGateService {
            service: Rc::new(service),
            min: self.min,
        }))
    }
}

pub struct SdkVersionGateService<S> {
    service: Rc<S>,
    min: SdkVersion,
}

impl<S, B> Service<ServiceRequest> for SdkVersionGateService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    forward_ready!(service);

    fn call(&self, req: ServiceRequest) -> Self::Future {
        let sdk = req
            .headers()
            .get("X-SDK-Version")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let too_old = match sdk.as_deref().map(SdkVersion::parse) {
            Some(Some(v)) => v < self.min,
            Some(None) => {
                tracing::debug!(sdk = ?sdk, "X-SDK-Version not semver, gate skipped");
                false
            }
            None => false,
        };
        if too_old {
            tracing::debug!(sdk = ?sdk, min = %self.min, "sdk too old");
            let resp = JsonApiError::new(ErrorCode::SdkTooOld)
                .with_details(serde_json::json!({ "min_sdk_version": self.min.to_string() }))
                .error_response();
            return Box::pin(ready(Ok(req.into_response(resp).map_into_right_body())));
        }
        let service = self.service.clone();
        Box::pin(async move { Ok(service.call(req).await?.map_into_left_body()) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_semver_core() {
        assert_eq!(SdkVersion::parse("0.2.9"), Some(SdkVersion(0, 2, 9)));
        assert_eq!(
            SdkVersion::parse("v1.0.0-beta.2"),
            Some(SdkVersion(1, 0, 0))
        );
        assert_eq!(SdkVersion::parse("1.2"), None);
        assert_eq!(SdkVersion::parse("1.2.3.4"), None);
        assert_eq!(SdkVersion::parse("x"), None);
        assert!(SdkVersion(0, 2, 9) < SdkVersion(0, 3, 0));
        assert!(SdkVersion(0, 10, 0) > SdkVersion(0, 9, 9));
    }

    #[test]
    fn release_id_ends_with_contract_hash() {
        assert!(CONTRACT_RELEASE_ID.ends_with(&format!("-{CONTRACT_HASH}")));
        assert_eq!(CONTRACT_HASH, mp_contract::CONTRACT_HASH);
    }
}
