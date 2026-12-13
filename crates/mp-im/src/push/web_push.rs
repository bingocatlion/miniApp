//! HTTP delivery of browser push subscriptions, with encrypted records and VAPID.

#[cfg(feature = "gateway-bin")]
pub mod delivery;
#[cfg(feature = "gateway-bin")]
pub mod http;
#[cfg(all(test, feature = "gateway-bin"))]
mod https_test;
mod record;
#[cfg(feature = "postgres")]
pub mod registry;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use reqwest::{header, Client, ClientBuilder, Request, StatusCode, Url};
use ring::{
    rand::SystemRandom,
    signature::{self, KeyPair as _},
};
use std::{collections::HashSet, time::Duration};
use zeroize::Zeroizing;

const MESSAGE_TTL_SECONDS: u16 = 60;
const VAPID_LIFETIME_SECONDS: i64 = 300;
const MAX_ENDPOINT_SIZE: usize = 2048;

/// A validated browser subscription, including its symmetric authentication secret.
pub struct WebPushSubscription {
    endpoint: Url,
    receiver_key: [u8; 65],
    auth: Zeroizing<[u8; 16]>,
}

/// Configuration and delivery failures that do not disclose a subscription endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WebPushError {
    #[error("invalid Web Push configuration")]
    InvalidConfiguration,
    #[error("malformed Web Push subscription")]
    InvalidSubscription,
    #[error("Web Push endpoint origin is not configured")]
    UntrustedOrigin,
    #[error("Web Push payload exceeds the single-record limit")]
    PayloadTooLarge,
    #[error("Web Push request could not be prepared")]
    RequestUnavailable,
    #[error("encrypted Web Push subscription is unavailable")]
    SubscriptionStorageUnavailable,
}

impl WebPushSubscription {
    /// Parses the fields of a browser's serializable subscription.
    pub fn new(endpoint: &str, receiver_key: &str, auth: &str) -> Result<Self, WebPushError> {
        let invalid = WebPushError::InvalidSubscription;
        let endpoint = push_url(endpoint).ok_or(invalid)?;
        if receiver_key.len() != 87 || auth.len() != 22 {
            return Err(invalid);
        }
        let mut key = [0; 65];
        let mut secret = Zeroizing::new([0; 16]);
        if URL_SAFE_NO_PAD.decode_slice(receiver_key, &mut key).ok() != Some(key.len())
            || key[0] != 4
            || URL_SAFE_NO_PAD.decode_slice(auth, secret.as_mut()).ok() != Some(secret.len())
        {
            return Err(invalid);
        }
        Ok(Self {
            endpoint,
            receiver_key: key,
            auth: secret,
        })
    }
}

/// Distinguishes provider acceptance, retired subscriptions and retryable delivery failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebPushOutcome {
    Accepted,
    ExpiredSubscription,
    CredentialRejected,
    Retry,
    Rejected,
}

/// Sends HTTPS Web Push messages to the configured push service origins.
pub struct WebPushTransport {
    client: Client,
    signing_key: signature::EcdsaKeyPair,
    subject: String,
    origins: HashSet<String>,
}

impl WebPushTransport {
    /// Loads the signing credential and the set of permitted push service origins.
    pub fn new(pkcs8: &[u8], subject: &str, origins: &[&str]) -> Result<Self, WebPushError> {
        let invalid = WebPushError::InvalidConfiguration;
        let contact = Url::parse(subject).map_err(|_| invalid)?;
        let contact_valid = match contact.scheme() {
            "mailto" => contact.path().contains('@'),
            "https" => push_url(subject).is_some(),
            _ => false,
        };
        if !contact_valid || origins.is_empty() {
            return Err(invalid);
        }
        let origins = origins
            .iter()
            .map(|configured| {
                let url = push_url(configured)?;
                (url.path() == "/" && url.query().is_none())
                    .then(|| url.origin().ascii_serialization())
            })
            .collect::<Option<HashSet<_>>>()
            .ok_or(invalid)?;
        let signing_key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            pkcs8,
            &SystemRandom::new(),
        )
        .map_err(|_| invalid)?;
        let client = push_client(Client::builder())?;
        Ok(Self {
            client,
            signing_key,
            subject: subject.to_owned(),
            origins,
        })
    }

    /// Returns the exact VAPID public key for PushManager.subscribe.
    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.signing_key.public_key().as_ref())
    }

    /// Extends provider TLS trust with a deployment-managed certificate.
    pub fn with_root_certificate(mut self, pem: &[u8]) -> Result<Self, WebPushError> {
        let certificate =
            reqwest::Certificate::from_pem(pem).map_err(|_| WebPushError::InvalidConfiguration)?;
        self.client = push_client(Client::builder().add_root_certificate(certificate))?;
        Ok(self)
    }

    /// Checks the configured provider origins before a browser subscription is persisted.
    pub fn validate_destination(
        &self,
        subscription: &WebPushSubscription,
    ) -> Result<(), WebPushError> {
        self.origins
            .contains(&subscription.endpoint.origin().ascii_serialization())
            .then_some(())
            .ok_or(WebPushError::UntrustedOrigin)
    }

    /// Sends a short-lived push request without following provider redirects.
    pub async fn send(
        &self,
        subscription: &WebPushSubscription,
        payload: &[u8],
        now: i64,
    ) -> Result<WebPushOutcome, WebPushError> {
        let request = self.request(subscription, payload, now)?;
        let Ok(response) = self.client.execute(request).await else {
            return Ok(WebPushOutcome::Retry);
        };
        Ok(match response.status() {
            status if status.is_success() => WebPushOutcome::Accepted,
            StatusCode::NOT_FOUND | StatusCode::GONE => WebPushOutcome::ExpiredSubscription,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => WebPushOutcome::CredentialRejected,
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_MANY_REQUESTS => WebPushOutcome::Retry,
            status if status.is_server_error() => WebPushOutcome::Retry,
            _ => WebPushOutcome::Rejected,
        })
    }

    /// Creates a single encrypted request whose VAPID audience is the destination origin.
    fn request(
        &self,
        subscription: &WebPushSubscription,
        payload: &[u8],
        now: i64,
    ) -> Result<Request, WebPushError> {
        let origin = subscription.endpoint.origin().ascii_serialization();
        self.validate_destination(subscription)?;
        if payload.len() > record::MAX_PLAINTEXT_SIZE {
            return Err(WebPushError::PayloadTooLarge);
        }
        let random = SystemRandom::new();
        let body = record::seal(
            &subscription.receiver_key,
            &subscription.auth,
            payload,
            &random,
        )
        .ok_or(WebPushError::RequestUnavailable)?;
        let authorization = self.authorization(&origin, now, &random)?;
        self.client
            .post(subscription.endpoint.clone())
            .header(header::AUTHORIZATION, authorization)
            .header(header::CONTENT_ENCODING, "aes128gcm")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .header("ttl", MESSAGE_TTL_SECONDS)
            .body(body)
            .build()
            .map_err(|_| WebPushError::RequestUnavailable)
    }

    /// Signs a short-lived ES256 token bound to the push service's origin.
    fn authorization(
        &self,
        origin: &str,
        now: i64,
        random: &SystemRandom,
    ) -> Result<header::HeaderValue, WebPushError> {
        let failure = WebPushError::RequestUnavailable;
        let expires_at = now
            .checked_add(VAPID_LIFETIME_SECONDS)
            .filter(|_| now >= 0)
            .ok_or(failure)?;
        let claims = serde_json::json!({ "aud": origin, "exp": expires_at, "sub": self.subject });
        let headers = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).map_err(|_| failure)?);
        let signed = format!("{headers}.{claims}");
        let signature = self
            .signing_key
            .sign(random, signed.as_bytes())
            .map_err(|_| failure)?;
        let signature = URL_SAFE_NO_PAD.encode(signature.as_ref());
        let mut value = header::HeaderValue::from_str(&format!(
            "vapid t={signed}.{signature}, k={}",
            self.public_key()
        ))
        .map_err(|_| failure)?;
        value.set_sensitive(true);
        Ok(value)
    }
}

/// Limits provider URLs to named HTTPS endpoints without credentials or fragments.
fn push_url(value: &str) -> Option<Url> {
    if value.len() > MAX_ENDPOINT_SIZE {
        return None;
    }
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.domain().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && url.as_str().len() <= MAX_ENDPOINT_SIZE)
        .then_some(url)
}

/// Keeps Web Push's authentication header and ciphertext on the validated origin.
fn push_client(builder: ClientBuilder) -> Result<Client, WebPushError> {
    builder
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|_| WebPushError::InvalidConfiguration)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{agreement, rand::SystemRandom, signature};
    use serde_json::Value;

    /// Confirms the token is origin-bound and the request body fits the push record contract.
    #[test]
    fn builds_an_encrypted_request_for_the_exact_allowed_audience() {
        let random = SystemRandom::new();
        let signing_key = signature::EcdsaKeyPair::generate_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &random,
        )
        .unwrap();
        let receiver =
            agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &random).unwrap();
        let receiver_key = URL_SAFE_NO_PAD.encode(receiver.compute_public_key().unwrap().as_ref());
        let auth = URL_SAFE_NO_PAD.encode([5; 16]);
        let approved = "https://push.example.test";
        let transport =
            WebPushTransport::new(signing_key.as_ref(), "mailto:im@example.test", &[approved])
                .unwrap();
        let endpoint = format!("{approved}/subscription?token=private");
        let subscription = WebPushSubscription::new(&endpoint, &receiver_key, &auth).unwrap();
        let plaintext = b"web-im-background-message";
        let now = 1_790_000_000;
        let request = transport.request(&subscription, plaintext, now).unwrap();
        assert_eq!(request.method(), reqwest::Method::POST);
        assert_eq!(request.url(), &Url::parse(&endpoint).unwrap());
        assert_eq!(request.headers()["content-encoding"], "aes128gcm");
        assert_eq!(request.headers()["ttl"], "60");
        let authorization = &request.headers()["authorization"];
        assert!(authorization.is_sensitive());
        let (token, public_key) = authorization
            .to_str()
            .unwrap()
            .strip_prefix("vapid t=")
            .unwrap()
            .split_once(", k=")
            .unwrap();
        let (signed, encoded_signature) = token.rsplit_once('.').unwrap();
        let (head, claims) = signed.split_once('.').unwrap();
        let json = |encoded| {
            serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(encoded).unwrap()).unwrap()
        };
        assert_eq!(json(head)["alg"], "ES256");
        assert_eq!(json(claims)["aud"], approved);
        assert_eq!(json(claims)["sub"], "mailto:im@example.test");
        assert_eq!(json(claims)["exp"], now + 300);
        let public_key = URL_SAFE_NO_PAD.decode(public_key).unwrap();
        signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &public_key)
            .verify(
                signed.as_bytes(),
                &URL_SAFE_NO_PAD.decode(encoded_signature).unwrap(),
            )
            .unwrap();
        let body = request.body().unwrap().as_bytes().unwrap();
        assert_eq!(body[20], 65);
        assert_ne!(&body[21..86], &public_key);
        assert_eq!(body.len(), 86 + plaintext.len() + 1 + 16);
        assert!(!body
            .windows(plaintext.len())
            .any(|window| window == plaintext));

        let untrusted = WebPushSubscription::new(
            "https://push.example.test.evil.test/x",
            &receiver_key,
            &auth,
        )
        .unwrap();
        assert_eq!(
            transport.request(&untrusted, plaintext, now).unwrap_err(),
            WebPushError::UntrustedOrigin
        );
    }

    /// Rejects ambiguous and local destinations before they can reach the HTTP client.
    #[test]
    fn rejects_endpoints_without_a_named_https_origin() {
        for input in [
            "http://push.example.test/subscription",
            "https://127.0.0.1/subscription",
            "https://user:pass@push.example.test/subscription",
            "https://push.example.test/subscription#extra",
            "file:///tmp/push",
        ] {
            assert!(super::push_url(input).is_none(), "validated {input}");
        }
    }
}
