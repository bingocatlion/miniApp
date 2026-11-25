//! Authentication for routes addressed by host-signed HTTP requests.

use std::{
    future::{ready, Ready},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use actix_web::{
    body::EitherBody,
    dev::{Service, ServiceRequest, ServiceResponse, Transform},
    web::{Bytes, BytesMut},
    Error, HttpMessage, HttpRequest, ResponseError,
};
use chrono::{DateTime, Utc};
use futures_util::{future::LocalBoxFuture, StreamExt};
use moka::future::Cache;
use serde_json::json;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError},
    repository::{
        diesel_impl::host_app::DieselHostAppRepository, HostAppRepository, HostSigningKey,
    },
    security::{
        host_signature::{decode_query_component, verify, HostSignatureRequest},
        kms::KmsEnvelope,
    },
    worker::Clock,
};

const MAX_BODY_BYTES: usize = 1024 * 1024;
const SIGNING_KEY_TTL: Duration = Duration::from_secs(300);
const SIGNING_KEY_CAPACITY: u64 = 100_000;

type SigningKey = Arc<Zeroizing<[u8; 32]>>;

/// Authenticates the raw HTTP request on a host-signed resource.
pub struct HostSignatureMiddleware {
    verifier: Arc<Verifier>,
}

struct Verifier {
    pool: DbPool,
    kms: Arc<dyn KmsEnvelope>,
    key_ref: String,
    clock: Arc<dyn Clock>,
    window_secs: u64,
    signing_keys: Cache<Uuid, SigningKey>,
}

struct PresentedSignature {
    host_key: String,
    timestamp: String,
    value: String,
}

impl HostSignatureMiddleware {
    /// Bind the serving pool, credential envelope provider, and request clock.
    pub fn new(
        pool: DbPool,
        kms: Arc<dyn KmsEnvelope>,
        key_ref: impl Into<String>,
        clock: Arc<dyn Clock>,
        window_secs: u64,
    ) -> Self {
        Self {
            verifier: Arc::new(Verifier {
                pool,
                kms,
                key_ref: key_ref.into(),
                clock,
                window_secs,
                signing_keys: Cache::builder()
                    .max_capacity(SIGNING_KEY_CAPACITY)
                    .time_to_live(SIGNING_KEY_TTL)
                    .build(),
            }),
        }
    }
}

impl<S, B> Transform<S, ServiceRequest> for HostSignatureMiddleware
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Transform = HostSignatureService<S>;
    type InitError = ();
    type Future = Ready<Result<Self::Transform, ()>>;

    /// Install the guard before the resource deserializes the body.
    fn new_transform(&self, service: S) -> Self::Future {
        ready(Ok(HostSignatureService {
            service: Rc::new(service),
            verifier: self.verifier.clone(),
        }))
    }
}

/// Resource service protected by host signature verification.
pub struct HostSignatureService<S> {
    service: Rc<S>,
    verifier: Arc<Verifier>,
}

impl<S, B> Service<ServiceRequest> for HostSignatureService<S>
where
    S: Service<ServiceRequest, Response = ServiceResponse<B>, Error = Error> + 'static,
    B: 'static,
{
    type Response = ServiceResponse<EitherBody<B>>;
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self::Response, Self::Error>>;

    actix_web::dev::forward_ready!(service);

    /// Verify the input before passing the original bytes to the handler.
    fn call(&self, mut request: ServiceRequest) -> Self::Future {
        let verifier = self.verifier.clone();
        let service = self.service.clone();
        Box::pin(async move {
            match verifier.authenticate(&mut request).await {
                Ok(body) => {
                    request.set_payload(body.into());
                    Ok(service.call(request).await?.map_into_left_body())
                }
                Err(error) => Ok(request
                    .into_response(error.error_response())
                    .map_into_right_body()),
            }
        })
    }
}

impl Verifier {
    /// Use PostgreSQL to decide whether a presented key can still verify requests.
    async fn authenticate(&self, request: &mut ServiceRequest) -> Result<Bytes, JsonApiError> {
        let presented = presented_signature(request.request())?;
        let now = self.clock.now();
        let state = self.load_live_key(presented.host_key, now).await?;
        validate_timestamp(&presented.timestamp, now.timestamp(), self.window_secs)?;
        let body = read_body(request).await?;
        let key = self.open_key(state).await?;
        let signed = HostSignatureRequest {
            method: request.method().as_str(),
            path: request.uri().path(),
            query: request.query_string(),
            timestamp: &presented.timestamp,
            body: &body,
        };
        if verify(&key, &signed, &presented.value).map_err(|_| invalid_signature())? {
            Ok(body)
        } else {
            Err(invalid_signature())
        }
    }

    /// Resolve one currently valid key under the serving role, without exposing SQL inputs.
    async fn load_live_key(
        &self,
        host_key: String,
        now: DateTime<Utc>,
    ) -> Result<HostSigningKey, JsonApiError> {
        let pool = self.pool.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = pool.get().map_err(|_| unavailable("database checkout"))?;
            DieselHostAppRepository
                .find_signing_key(&mut conn, &host_key, now)
                .map_err(|_| unavailable("database lookup"))?
                .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))
        })
        .await
        .map_err(|_| unavailable("database task"))?
    }

    /// Cache plaintext key bytes only in this process, keyed by the immutable database UUID.
    async fn open_key(&self, live: HostSigningKey) -> Result<SigningKey, JsonApiError> {
        self.signing_keys
            .try_get_with(live.key.id, async {
                let opened = self
                    .kms
                    .unwrap(&self.key_ref, live.sign_key_enc.expose())
                    .await
                    .map_err(|_| ())?;
                let bytes = <[u8; 32]>::try_from(opened.as_slice()).map_err(|_| ())?;
                Ok::<_, ()>(Arc::new(Zeroizing::new(bytes)))
            })
            .await
            .map_err(|_| unavailable("KMS unwrap"))
    }
}

/// Read one complete header tuple or parse the query tuple with the signer's decoding rules.
fn presented_signature(request: &HttpRequest) -> Result<PresentedSignature, JsonApiError> {
    const HEADERS: [&str; 3] = ["x-host-key", "x-host-ts", "x-host-sign"];
    let [host_key, timestamp, value] = if HEADERS
        .iter()
        .any(|name| request.headers().contains_key(*name))
    {
        [
            unique_header(request, HEADERS[0])?,
            unique_header(request, HEADERS[1])?,
            unique_header(request, HEADERS[2])?,
        ]
    } else {
        let mut parts = [None, None, None];
        for field in request
            .query_string()
            .split('&')
            .filter(|field| !field.is_empty())
        {
            let (name, value) = field.split_once('=').unwrap_or((field, ""));
            let name = decode_query_component(name).map_err(|_| invalid_signature())?;
            let index = match name.as_str() {
                "host" => 0,
                "ts" => 1,
                "sign" => 2,
                _ => continue,
            };
            let value = decode_query_component(value).map_err(|_| invalid_signature())?;
            if parts[index].replace(value).is_some() {
                return Err(invalid_signature());
            }
        }
        parts
    };
    Ok(PresentedSignature {
        host_key: host_key
            .filter(|value| !value.is_empty())
            .ok_or_else(|| JsonApiError::new(ErrorCode::HostKeyInvalid))?,
        timestamp: timestamp.unwrap_or_default(),
        value: value.unwrap_or_default(),
    })
}

/// Accept one header field and reject ambiguous repeats.
fn unique_header(request: &HttpRequest, name: &str) -> Result<Option<String>, JsonApiError> {
    let mut values = request.headers().get_all(name);
    let value = values.next();
    if values.next().is_some() {
        return Err(invalid_signature());
    }
    value
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .map_err(|_| invalid_signature())
        })
        .transpose()
}

/// Accept the two inclusive boundaries of the configured timestamp window.
fn validate_timestamp(timestamp: &str, now: i64, window_secs: u64) -> Result<(), JsonApiError> {
    if timestamp
        .parse::<i64>()
        .is_ok_and(|value| now.abs_diff(value) <= window_secs)
    {
        Ok(())
    } else {
        Err(invalid_signature().with_details(json!({"reason": "stale"})))
    }
}

/// Buffer at most one MiB before returning the exact bytes used to calculate the HMAC.
async fn read_body(request: &mut ServiceRequest) -> Result<Bytes, JsonApiError> {
    let mut body = BytesMut::new();
    let mut payload = request.take_payload();
    while let Some(next) = payload.next().await {
        let chunk = next.map_err(|_| JsonApiError::invalid_fields(&[("body", "invalid")]))?;
        if body.len().saturating_add(chunk.len()) > MAX_BODY_BYTES {
            return Err(JsonApiError::invalid_fields(&[("body", "too_large")]));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body.freeze())
}

/// Keep rejected authentication details free of submitted signature or key text.
fn invalid_signature() -> JsonApiError {
    JsonApiError::new(ErrorCode::SignatureInvalid)
}

/// Report dependency failure without disclosing key envelopes or query parameters.
fn unavailable(stage: &'static str) -> JsonApiError {
    tracing::warn!(stage, "host signature verifier unavailable");
    JsonApiError::new(ErrorCode::ServiceUnavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The timestamp window includes both of its 300-second endpoints.
    #[test]
    fn should_accept_ts_exactly_300s_old() {
        let now = 1_790_000_000_i64;
        for timestamp in [now - 300, now, now + 300] {
            validate_timestamp(&timestamp.to_string(), now, 300).unwrap();
        }
    }

    /// Past and future timestamps beyond the window return the same stable error.
    #[test]
    fn should_reject_301s_with_reason_stale() {
        let now = 1_790_000_000_i64;
        for timestamp in [
            (now - 301).to_string(),
            (now + 301).to_string(),
            i64::MIN.to_string(),
            i64::MAX.to_string(),
            String::new(),
            "1790000000.0".into(),
        ] {
            let err = validate_timestamp(&timestamp, now, 300).unwrap_err();
            assert_eq!(err.code, ErrorCode::SignatureInvalid);
            assert_eq!(err.details.unwrap()["reason"], "stale");
        }
    }
}
