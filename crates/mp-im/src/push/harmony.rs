//! HarmonyOS NEXT Push Kit v3 provider.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use jsonwebtoken::{Algorithm, EncodingKey, Header};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::push::token_registration::HARMONY_TOKEN_TYPE;
use mp_kernel::{clock::Clock, im_push::DevicePushProvider};

use super::provider::{ExternalPushProvider, PushPayload, PushResult};

const PUSH_KIT_URL: &str = "https://push-api.cloud.huawei.com";
const PUSH_KIT_AUDIENCE: &str = "https://oauth-login.cloud.huawei.com/oauth2/v3/token";
const JWT_TTL_SECS: i64 = 3_600;
const JWT_REFRESH_MARGIN_SECS: i64 = 5 * 60;

/// Service account fields used to sign Huawei Push Kit requests.
#[derive(Deserialize)]
pub struct HarmonyCredential {
    pub project_id: String,
    pub key_id: String,
    pub sub_account: String,
    pub private_key: String,
}

/// Huawei Push Kit provider for HarmonyOS NEXT devices.
pub struct HarmonyProvider {
    client: reqwest::Client,
    url: String,
    signer: EncodingKey,
    header: Header,
    issuer: String,
    clock: Arc<dyn Clock>,
    jwt_cache: Mutex<Option<CachedJwt>>,
}

struct CachedJwt {
    token: Arc<str>,
    refresh_at: i64,
}

enum PushAttempt {
    RefreshJwt,
    Complete(PushResult),
}

#[derive(Serialize)]
struct PushKitClaims<'a> {
    iss: &'a str,
    aud: &'static str,
    iat: i64,
    exp: i64,
}

#[derive(Deserialize)]
struct PushKitResponse {
    code: String,
}

impl HarmonyProvider {
    /// Uses the Huawei v3 endpoint with one host's service account.
    pub fn from_host_credential(
        credential: HarmonyCredential,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, &'static str> {
        Self::with_endpoint(credential, clock, PUSH_KIT_URL)
    }

    /// Creates the provider for a trusted Push Kit endpoint and clock.
    fn with_endpoint(
        credential: HarmonyCredential,
        clock: Arc<dyn Clock>,
        base_url: &str,
    ) -> Result<Self, &'static str> {
        if credential.project_id.is_empty()
            || !credential.project_id.bytes().all(|c| c.is_ascii_digit())
            || credential.key_id.trim().is_empty()
            || credential.sub_account.trim().is_empty()
        {
            return Err("invalid Harmony service account metadata");
        }
        let pem = Zeroizing::new(credential.private_key);
        let signer =
            EncodingKey::from_rsa_pem(pem.as_bytes()).map_err(|_| "invalid Harmony signing key")?;
        let mut header = Header::new(Algorithm::PS256);
        header.kid = Some(credential.key_id);
        let client_builder = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(test)]
        let client_builder = client_builder.no_proxy();
        let client = client_builder
            .build()
            .map_err(|_| "Harmony HTTP client unavailable")?;
        Ok(Self {
            client,
            url: format!("{base_url}/v3/{}/messages:send", credential.project_id),
            signer,
            header,
            issuer: credential.sub_account,
            clock,
            jwt_cache: Mutex::new(None),
        })
    }

    /// Reuses a fresh JWT unless it is the token that a request just rejected.
    fn jwt(&self, rejected: Option<&Arc<str>>) -> Result<Arc<str>, PushResult> {
        let now = self.clock.now().timestamp();
        let mut cached = self
            .jwt_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(jwt) = cached.as_ref().filter(|jwt| {
            now < jwt.refresh_at && rejected.is_none_or(|old| !Arc::ptr_eq(old, &jwt.token))
        }) {
            return Ok(jwt.token.clone());
        }
        let claims = PushKitClaims {
            iss: &self.issuer,
            aud: PUSH_KIT_AUDIENCE,
            iat: now,
            exp: now + JWT_TTL_SECS,
        };
        let token: Arc<str> = jsonwebtoken::encode(&self.header, &claims, &self.signer)
            .map_err(|_| PushResult::Unavailable("Harmony JWT signing failed".into()))?
            .into();
        *cached = Some(CachedJwt {
            token: token.clone(),
            refresh_at: claims.exp - JWT_REFRESH_MARGIN_SECS,
        });
        Ok(token)
    }

    /// Sends the signed request and classifies the vendor status without returning its body.
    async fn post(&self, jwt: &str, body: &Value) -> PushAttempt {
        let response = self
            .client
            .post(&self.url)
            .bearer_auth(jwt)
            .header("push-type", "0")
            .json(body)
            .send()
            .await;
        let Ok(response) = response else {
            return PushAttempt::Complete(PushResult::Transient(
                "Harmony HTTP request failed".into(),
            ));
        };
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return PushAttempt::RefreshJwt;
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            return PushAttempt::Complete(PushResult::CredentialRejected);
        }
        if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            return PushAttempt::Complete(PushResult::Transient(
                "Harmony Push Kit temporarily unavailable".into(),
            ));
        }
        let code = response
            .json::<PushKitResponse>()
            .await
            .ok()
            .map(|reply| reply.code);
        match code.as_deref() {
            Some("80000000") if status.is_success() => PushAttempt::Complete(PushResult::Sent),
            Some("80200001" | "80200003" | "80200005") => PushAttempt::RefreshJwt,
            Some("80300002") => PushAttempt::Complete(PushResult::CredentialRejected),
            Some("80300007") => PushAttempt::Complete(PushResult::InvalidToken),
            Some("81000001") => PushAttempt::Complete(PushResult::Transient(
                "Harmony Push Kit temporarily unavailable".into(),
            )),
            _ => PushAttempt::Complete(PushResult::Unavailable(
                "Harmony Push Kit rejected the request".into(),
            )),
        }
    }
}

impl std::fmt::Debug for HarmonyProvider {
    /// Keeps service account data out of provider diagnostics.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HarmonyProvider").finish_non_exhaustive()
    }
}

/// Builds one generic IM alert with the routing metadata used when tapping it.
fn alert_body(device_token: &str, payload: &PushPayload) -> Value {
    let mut data = serde_json::Map::from_iter([("type".into(), json!("im"))]);
    for key in ["session_ref", "unread"] {
        if let Some(value) = payload.data.get(key) {
            data.insert(key.into(), json!(value));
        }
    }
    json!({
        "payload": {
            "notification": {
                "category": "IM",
                "title": "New message",
                "body": "Open the app to view the message.",
                "clickAction": {"actionType": 0, "data": data}
            }
        },
        "target": {"token": [device_token]}
    })
}

#[async_trait::async_trait]
impl ExternalPushProvider for HarmonyProvider {
    /// Returns the registered platform provider name.
    fn name(&self) -> &str {
        "harmony"
    }

    /// Retries once with a refreshed JWT only when Push Kit rejects the current JWT.
    async fn send(&self, device_token: &str, payload: &PushPayload) -> PushResult {
        let body = alert_body(device_token, payload);
        let mut rejected = None;
        for _ in 0..2 {
            let jwt = match self.jwt(rejected.as_ref()) {
                Ok(token) => token,
                Err(error) => return error,
            };
            match self.post(&jwt, &body).await {
                PushAttempt::Complete(result) => return result,
                PushAttempt::RefreshJwt => rejected = Some(jwt),
            }
        }
        let mut cached = self
            .jwt_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if cached
            .as_ref()
            .zip(rejected.as_ref())
            .is_some_and(|(cached, rejected)| Arc::ptr_eq(&cached.token, rejected))
        {
            *cached = None;
        }
        PushResult::CredentialRejected
    }

    /// Delivers only a registered Harmony endpoint with its standard device token shape.
    async fn send_endpoint(
        &self,
        endpoint: &super::token_targets::ResolvedDeviceTokenEndpoint,
        payload: &PushPayload,
    ) -> PushResult {
        if endpoint.provider != DevicePushProvider::Harmony
            || endpoint.key.token_type != HARMONY_TOKEN_TYPE
            || endpoint.app_sandbox
            || endpoint.key.app_sandbox
            || endpoint.apns_voip
        {
            return PushResult::Unavailable("invalid Harmony endpoint mode".into());
        }
        if !matches!(endpoint.open_secret(), Ok(None)) {
            return PushResult::Unavailable("invalid Harmony endpoint secret".into());
        }
        let token = match endpoint
            .open_token()
            .ok()
            .and_then(|token| String::from_utf8(token).ok())
        {
            Some(token) => Zeroizing::new(token),
            None => return PushResult::Unavailable("Harmony device token is unavailable".into()),
        };
        self.send(&token, payload).await
    }

    /// Construction validates all signing inputs.
    fn is_available(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod harmony_push_contract_test {
    use super::*;
    use crate::push::test_http;
    use mp_kernel::clock::SystemClock;
    use std::sync::atomic::{AtomicI64, Ordering};

    struct FixtureClock(AtomicI64);

    impl Clock for FixtureClock {
        /// Reads a test-controlled timestamp.
        fn now(&self) -> chrono::DateTime<chrono::Utc> {
            chrono::DateTime::from_timestamp(self.0.load(Ordering::SeqCst), 0).unwrap()
        }
    }

    /// Builds a test service account backed by a disposable signing key.
    fn credentials() -> HarmonyCredential {
        HarmonyCredential {
            project_id: "123456789".into(),
            key_id: "fixture-key-id".into(),
            sub_account: "fixture-account".into(),
            private_key: test_http::test_rsa_private_key(),
        }
    }

    /// Builds a delivery request containing the app's routing metadata.
    fn payload() -> PushPayload {
        PushPayload {
            title: Some("Private chat title".into()),
            body: Some("Private message text".into()),
            data: [
                ("type".into(), "im".into()),
                ("session_ref".into(), "fixture-session".into()),
                ("unread".into(), "4".into()),
            ]
            .into(),
            badge: Some(4),
            sound: None,
        }
    }

    /// Returns the recorded value of a case-insensitive HTTP header.
    fn header<'a>(request: &'a test_http::Request, name: &str) -> &'a str {
        request
            .headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.trim()))
            .unwrap()
    }

    /// Exercises the actual signed HTTPS request shape against a local replay endpoint.
    #[tokio::test]
    async fn should_send_one_alert_when_push_kit_returns_success() {
        let (base_url, requests, server) =
            test_http::spawn(vec![(200, r#"{"code":"80000000","msg":"Success"}"#.into())]);
        let provider =
            HarmonyProvider::with_endpoint(credentials(), Arc::new(SystemClock), &base_url)
                .unwrap();
        assert!(matches!(
            provider.send("fixture-device", &payload()).await,
            PushResult::Sent
        ));
        server.join().unwrap();
        let request = requests.try_recv().unwrap();
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v3/123456789/messages:send");
        assert_eq!(header(&request, "push-type"), "0");
        let jwt = header(&request, "authorization")
            .strip_prefix("Bearer ")
            .unwrap();
        let jwt_header = jsonwebtoken::decode_header(jwt).unwrap();
        assert_eq!(jwt_header.alg, jsonwebtoken::Algorithm::PS256);
        assert_eq!(jwt_header.kid.as_deref(), Some("fixture-key-id"));
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(
            body["target"]["token"],
            serde_json::json!(["fixture-device"])
        );
        let notification = &body["payload"]["notification"];
        assert_eq!(notification["category"], "IM");
        assert_eq!(
            notification["clickAction"]["data"]["session_ref"],
            "fixture-session"
        );
        assert_eq!(notification["clickAction"]["data"]["unread"], "4");
        assert!(!body.to_string().contains("Private"));
    }

    /// Reuses an accepted JWT and refreshes it once when Push Kit responds with 401.
    #[tokio::test]
    async fn should_refresh_cached_jwt_when_push_kit_returns_unauthorized() {
        let (base_url, requests, server) = test_http::spawn(vec![
            (200, r#"{"code":"80000000","msg":"Success"}"#.into()),
            (401, r#"{"code":"80200005","msg":"JWT expired"}"#.into()),
            (200, r#"{"code":"80000000","msg":"Success"}"#.into()),
        ]);
        let provider =
            HarmonyProvider::with_endpoint(credentials(), Arc::new(SystemClock), &base_url)
                .unwrap();
        assert!(matches!(
            provider.send("fixture-device", &payload()).await,
            PushResult::Sent
        ));
        assert!(matches!(
            provider.send("fixture-device", &payload()).await,
            PushResult::Sent
        ));
        server.join().unwrap();
        let requests = requests.try_iter().collect::<Vec<_>>();
        assert_eq!(requests.len(), 3);
        assert_eq!(
            header(&requests[0], "authorization"),
            header(&requests[1], "authorization")
        );
        assert_ne!(
            header(&requests[1], "authorization"),
            header(&requests[2], "authorization")
        );
        assert_eq!(requests[1].body, requests[2].body);
    }

    /// Interprets the vendor's all-tokens-invalid response for one routed device.
    #[tokio::test]
    async fn should_mark_device_token_invalid_when_push_kit_returns_80300007() {
        let (base_url, requests, server) = test_http::spawn(vec![(
            200,
            r#"{"code":"80300007","msg":"All tokens are invalid."}"#.into(),
        )]);
        let provider =
            HarmonyProvider::with_endpoint(credentials(), Arc::new(SystemClock), &base_url)
                .unwrap();
        assert!(matches!(
            provider.send("fixture-device", &payload()).await,
            PushResult::InvalidToken
        ));
        server.join().unwrap();
        assert_eq!(requests.try_iter().count(), 1);
    }

    /// Refreshes the bearer exactly five minutes before its one-hour expiration.
    #[tokio::test]
    async fn should_refresh_jwt_at_the_five_minute_margin() {
        let clock = Arc::new(FixtureClock(AtomicI64::new(1_770_000_000)));
        let (base_url, requests, server) =
            test_http::spawn(vec![(200, r#"{"code":"80000000"}"#.into()); 3]);
        let provider =
            HarmonyProvider::with_endpoint(credentials(), clock.clone(), &base_url).unwrap();
        for advance in [0, 3299, 1] {
            clock.0.fetch_add(advance, Ordering::SeqCst);
            assert!(matches!(
                provider.send("fixture-device", &payload()).await,
                PushResult::Sent
            ));
        }
        server.join().unwrap();
        let requests = requests.try_iter().collect::<Vec<_>>();
        assert_eq!(
            header(&requests[0], "authorization"),
            header(&requests[1], "authorization")
        );
        assert_ne!(
            header(&requests[1], "authorization"),
            header(&requests[2], "authorization")
        );
    }

    /// Stops after the second authentication rejection and discards the rejected cached token.
    #[tokio::test]
    async fn should_stop_retrying_when_a_refreshed_jwt_is_also_rejected() {
        let (base_url, requests, server) = test_http::spawn(vec![
            (401, r#"{"code":"80200005"}"#.into()),
            (401, r#"{"code":"80200001"}"#.into()),
            (200, r#"{"code":"80000000"}"#.into()),
        ]);
        let provider =
            HarmonyProvider::with_endpoint(credentials(), Arc::new(SystemClock), &base_url)
                .unwrap();
        let result = provider.send("fixture-device", &payload()).await;
        assert!(
            matches!(result, PushResult::CredentialRejected),
            "{result:?}"
        );
        let first = requests.try_recv().unwrap();
        let second = requests.try_recv().unwrap();
        assert!(requests.try_recv().is_err());
        assert_ne!(
            header(&first, "authorization"),
            header(&second, "authorization")
        );
        assert!(matches!(
            provider.send("fixture-device", &payload()).await,
            PushResult::Sent
        ));
        server.join().unwrap();
        let third = requests.try_recv().unwrap();
        assert_ne!(
            header(&third, "authorization"),
            header(&second, "authorization")
        );
    }
}
