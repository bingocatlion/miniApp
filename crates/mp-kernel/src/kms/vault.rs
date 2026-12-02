//! Remote secret wrapping and Ed25519 operations using the Vault Transit HTTP API.

use super::{KmsEnvelope, KmsEnvelopeError};
use base64::{engine::general_purpose::STANDARD, Engine};
use reqwest::{header, redirect, Client, Method, RequestBuilder, Url};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::HashMap, net::IpAddr, path::Path, time::Duration};
use zeroize::Zeroizing;

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// HTTP client for one configured Vault Transit mount. Tokens are only sent to that origin.
#[derive(Clone)]
pub struct VaultTransit {
    client: Client,
    endpoint: Url,
}

impl VaultTransit {
    /// Validates the endpoint and token before any secret or network request is opened.
    pub fn new(
        run_mode: &str,
        address: &str,
        token: &str,
        mount: Option<&str>,
        namespace: Option<&str>,
        ca_file: Option<&Path>,
    ) -> Result<Self, KmsEnvelopeError> {
        let invalid = || KmsEnvelopeError::InvalidVaultConfiguration;
        let mut endpoint = Url::parse(address.trim()).map_err(|_| invalid())?;
        if endpoint.host().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !(endpoint.scheme() == "https"
                || (endpoint.scheme() == "http"
                    && run_mode == "development"
                    && is_loopback(&endpoint)))
        {
            return Err(invalid());
        }
        let mount = mount.unwrap_or("transit");
        if !mount.split('/').all(valid_path_segment) {
            return Err(invalid());
        }
        endpoint
            .path_segments_mut()
            .map_err(|_| KmsEnvelopeError::InvalidVaultConfiguration)?
            .pop_if_empty()
            .push("v1")
            .extend(mount.split('/'));

        let mut headers = header::HeaderMap::new();
        let mut token = header::HeaderValue::from_str(token.trim())
            .ok()
            .filter(|token| !token.is_empty())
            .ok_or(KmsEnvelopeError::InvalidVaultConfiguration)?;
        token.set_sensitive(true);
        headers.insert("x-vault-token", token);
        if let Some(namespace) = namespace {
            headers.insert(
                "x-vault-namespace",
                header::HeaderValue::from_str(namespace)
                    .ok()
                    .filter(|value| !value.is_empty())
                    .ok_or(KmsEnvelopeError::InvalidVaultConfiguration)?,
            );
        }

        let mut client = Client::builder()
            .default_headers(headers)
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(10));
        if let Some(ca_file) = ca_file {
            let pem =
                std::fs::read(ca_file).map_err(|_| KmsEnvelopeError::InvalidVaultConfiguration)?;
            let certificates = reqwest::Certificate::from_pem_bundle(&pem)
                .map_err(|_| KmsEnvelopeError::InvalidVaultConfiguration)?;
            if certificates.is_empty() {
                return Err(KmsEnvelopeError::InvalidVaultConfiguration);
            }
            for certificate in certificates {
                client = client.add_root_certificate(certificate);
            }
        }
        Ok(Self {
            client: client
                .build()
                .map_err(|_| KmsEnvelopeError::InvalidVaultConfiguration)?,
            endpoint,
        })
    }

    /// Loads the public half of the configured Ed25519 key version.
    pub async fn ed25519_public_key(
        &self,
        key: &str,
        version: u32,
    ) -> Result<[u8; 32], KmsEnvelopeError> {
        #[derive(Deserialize)]
        struct KeyRing {
            #[serde(rename = "type")]
            kind: String,
            keys: HashMap<String, KeyVersion>,
        }
        #[derive(Deserialize)]
        struct KeyVersion {
            public_key: String,
        }
        let request = self.request(Method::GET, "keys", key)?;
        let response: KeyRing = self
            .read_data(request)
            .await
            .ok_or(KmsEnvelopeError::BackendUnavailable)?;
        response
            .keys
            .get(&version.to_string())
            .filter(|_| response.kind == "ed25519")
            .and_then(|key| STANDARD.decode(&key.public_key).ok())
            .and_then(|key| key.try_into().ok())
            .ok_or(KmsEnvelopeError::BackendUnavailable)
    }

    /// Signs the original bytes using the pinned Ed25519 version and validates Vault's response.
    pub async fn sign_ed25519(
        &self,
        key: &str,
        version: u32,
        payload: &[u8],
    ) -> Result<[u8; 64], KmsEnvelopeError> {
        #[derive(Serialize)]
        struct SignRequest {
            input: String,
            key_version: u32,
        }
        #[derive(Deserialize)]
        struct Signature {
            signature: String,
        }
        let request = self.request(Method::POST, "sign", key)?.json(&SignRequest {
            input: STANDARD.encode(payload),
            key_version: version,
        });
        let response: Signature = self
            .read_data(request)
            .await
            .ok_or(KmsEnvelopeError::BackendUnavailable)?;
        let (actual_version, body) =
            versioned_payload(&response.signature).ok_or(KmsEnvelopeError::BackendUnavailable)?;
        STANDARD
            .decode(body)
            .ok()
            .and_then(|signature| signature.try_into().ok())
            .filter(|_| actual_version == version)
            .ok_or(KmsEnvelopeError::BackendUnavailable)
    }

    /// Signs the original JWS input with the pinned RSA key version and SHA-256.
    pub async fn sign_rs256(
        &self,
        key: &str,
        version: u32,
        payload: &[u8],
    ) -> Result<Vec<u8>, KmsEnvelopeError> {
        #[derive(Deserialize)]
        struct Signature {
            signature: String,
        }

        let request = self
            .request(Method::POST, "sign", key)?
            .json(&serde_json::json!({
                "input": STANDARD.encode(payload), "key_version": version,
                "hash_algorithm": "sha2-256", "signature_algorithm": "pkcs1v15",
            }));
        let response: Signature = self
            .read_data(request)
            .await
            .ok_or(KmsEnvelopeError::BackendUnavailable)?;
        let (actual_version, body) =
            versioned_payload(&response.signature).ok_or(KmsEnvelopeError::BackendUnavailable)?;
        STANDARD
            .decode(body)
            .ok()
            .filter(|signature| actual_version == version && (256..=512).contains(&signature.len()))
            .ok_or(KmsEnvelopeError::BackendUnavailable)
    }

    /// Builds one request using only validated mount, operation and key path segments.
    fn request(
        &self,
        method: Method,
        operation: &str,
        key: &str,
    ) -> Result<RequestBuilder, KmsEnvelopeError> {
        if !valid_path_segment(key) {
            return Err(KmsEnvelopeError::InvalidVaultConfiguration);
        }
        let mut url = self.endpoint.clone();
        url.path_segments_mut()
            .map_err(|_| KmsEnvelopeError::InvalidVaultConfiguration)?
            .push(operation)
            .push(key);
        Ok(self.client.request(method, url))
    }

    /// Limits response allocation and keeps response bodies and credentials out of diagnostics.
    async fn read_data<T: DeserializeOwned>(&self, request: RequestBuilder) -> Option<T> {
        #[derive(Deserialize)]
        struct Response<T> {
            data: T,
        }
        let mut response = request.send().await.ok()?.error_for_status().ok()?;
        if !response.status().is_success() {
            return None;
        }
        let mut body = Zeroizing::new(Vec::new());
        while let Some(chunk) = response.chunk().await.ok()? {
            if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return None;
            }
            body.extend_from_slice(&chunk);
        }
        serde_json::from_slice::<Response<T>>(&body)
            .ok()
            .map(|response| response.data)
    }
}

#[async_trait::async_trait]
impl KmsEnvelope for VaultTransit {
    /// Wraps a secret with the named Vault key and authenticates the full reference.
    async fn wrap(&self, key_ref: &str, plaintext: &[u8]) -> Result<Vec<u8>, KmsEnvelopeError> {
        #[derive(Serialize)]
        struct EncryptRequest<'a> {
            plaintext: &'a str,
            associated_data: String,
        }
        #[derive(Deserialize)]
        struct Ciphertext {
            ciphertext: String,
        }
        let key = key_ref
            .strip_prefix("vault:")
            .ok_or(KmsEnvelopeError::EncryptionUnavailable)?;
        let plaintext = Zeroizing::new(STANDARD.encode(plaintext));
        let request = self
            .request(Method::POST, "encrypt", key)?
            .json(&EncryptRequest {
                plaintext: plaintext.as_str(),
                associated_data: STANDARD.encode(key_ref.as_bytes()),
            });
        let result: Ciphertext = self
            .read_data(request)
            .await
            .ok_or(KmsEnvelopeError::EncryptionUnavailable)?;
        versioned_payload(&result.ciphertext).ok_or(KmsEnvelopeError::EncryptionUnavailable)?;
        Ok(result.ciphertext.into_bytes())
    }

    /// Opens a Vault envelope under the same full reference, including older Vault key versions.
    async fn unwrap(
        &self,
        key_ref: &str,
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>, KmsEnvelopeError> {
        #[derive(Serialize)]
        struct DecryptRequest<'a> {
            ciphertext: &'a str,
            associated_data: String,
        }
        #[derive(Deserialize)]
        struct Plaintext {
            plaintext: String,
        }
        let key = key_ref
            .strip_prefix("vault:")
            .ok_or(KmsEnvelopeError::AuthenticationFailed)?;
        let ciphertext =
            std::str::from_utf8(envelope).map_err(|_| KmsEnvelopeError::AuthenticationFailed)?;
        versioned_payload(ciphertext).ok_or(KmsEnvelopeError::AuthenticationFailed)?;
        let request = self
            .request(Method::POST, "decrypt", key)?
            .json(&DecryptRequest {
                ciphertext,
                associated_data: STANDARD.encode(key_ref.as_bytes()),
            });
        let result: Plaintext = self
            .read_data(request)
            .await
            .ok_or(KmsEnvelopeError::AuthenticationFailed)?;
        let encoded = Zeroizing::new(result.plaintext);
        STANDARD
            .decode(encoded.as_bytes())
            .map(Zeroizing::new)
            .map_err(|_| KmsEnvelopeError::AuthenticationFailed)
    }
}

/// Vault returns both signatures and ciphertexts in its versioned format.
fn versioned_payload(value: &str) -> Option<(u32, &str)> {
    let (version, payload) = value.strip_prefix("vault:v")?.split_once(':')?;
    let version = version.parse::<u32>().ok()?;
    (version > 0 && !payload.is_empty()).then_some((version, payload))
}

/// Restricts configured path segments to Vault resource names without dot traversal.
fn valid_path_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Cleartext is available to loopback fixtures in development only.
fn is_loopback(address: &Url) -> bool {
    address
        .host_str()
        .and_then(|host| host.trim_matches(['[', ']']).parse::<IpAddr>().ok())
        .is_some_and(|address| address.is_loopback())
}
