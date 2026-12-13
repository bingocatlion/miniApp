//! Endpoint registration and discovery for relay-only Wire2 devices.

use std::{collections::HashSet, sync::Arc};

use im_protocol::{
    protocol::{
        ApiMethodId, P2pCallDeviceKeyProof, P2pCallGetDeviceKeyRequest,
        P2pCallGetDeviceKeyResponse, P2pCallPublishDeviceKeyRequest,
        P2pCallPublishDeviceKeyResponse, P2pDevicePeer, P2pEndpointInfo, P2pPeerListRequest,
        P2pPeerListResponse, P2pPeerRegisterRequest, P2pPeerRegisterResponse,
        P2pPeerUnregisterRequest, P2pPeerUnregisterResponse,
    },
    wire2::{control::MESSAGE_ENVELOPE_V2, SessionHandle},
};
use mp_kernel::{
    device_certificate::SignedDeviceCertificate,
    im_call_device_key_proof::{CallDeviceKeyOwner, CallDeviceKeyStatement},
};
use prost::Message;
use ring::signature::{UnparsedPublicKey, ED25519};

use crate::{
    errors::{Result, SdkError},
    im::session_rpc::SessionRpcTransport,
    wire2_config::EnvelopeSyncScope,
};

use super::{
    account_call::{call_device, matches_call_link},
    P2pDeviceTarget,
};

const REGISTRATION_TTL_SECONDS: i64 = 60;
// The peer registry requires a nonempty ticket field even when web_relay_only is set.
const RELAY_ENDPOINT_TICKET: &str = "wire2-call-relay";

/// A registered device that can be addressed by the call signaling service.
pub struct Wire2CallDevice {
    /// Exact coordinates for creating a call.
    pub target: P2pDeviceTarget,
    /// Display name attached to the registration.
    pub device_name: String,
    /// Whether the peer advertised relay-only transport.
    pub relay_only: bool,
}

/// Device-owned key material to publish using the current Auth certificate.
pub struct Wire2CallKeyPublication {
    pub device_key_ref: String,
    pub revision: i64,
    pub expires_at: i64,
    pub public_key: [u8; 32],
    pub signature: [u8; 64],
}

/// A peer encryption key and the signing identity confirmed by the authenticated directory.
pub struct Wire2CallDeviceKey {
    pub target: P2pDeviceTarget,
    pub publication: Wire2CallKeyPublication,
    pub signing_public_key: [u8; 32],
}

impl Wire2CallKeyPublication {
    /// Confirms the public key is signed for exactly the supplied Wire2 device.
    fn verify(&self, target: &P2pDeviceTarget, signer: &[u8; 32], now: i64) -> Result<()> {
        let statement = CallDeviceKeyStatement {
            owner: CallDeviceKeyOwner {
                app_id: target.app_id,
                account_id: target.account_id,
                device_id: target.device_id,
                device_key_ref: &self.device_key_ref,
            },
            revision: self.revision,
            expires_at: self.expires_at,
            public_key: self.public_key,
        };
        if self.expires_at <= now {
            return Err(invalid_response());
        }
        let input = statement.signing_input().map_err(|_| invalid_response())?;
        UnparsedPublicKey::new(&ED25519, signer)
            .verify(&input, &self.signature)
            .map_err(|_| invalid_response())
    }
}

/// The current account's directory for finding call devices.
pub struct Wire2CallDirectory {
    rpc: Arc<dyn SessionRpcTransport>,
    scope: EnvelopeSyncScope,
    link: SessionHandle,
    local: P2pDeviceTarget,
}

impl Wire2CallDirectory {
    /// Captures the current v2 device link from the account session.
    pub(crate) fn new(rpc: Arc<dyn SessionRpcTransport>, account: i64) -> Result<Self> {
        let scope = rpc
            .envelope_sync_scope()
            .filter(|_| rpc.has_negotiated_capability(MESSAGE_ENVELOPE_V2))
            .ok_or_else(invalid_link)?;
        let local = call_device(&scope)
            .filter(|device| device.account_id == account)
            .ok_or_else(invalid_link)?;
        let link = rpc.wire2_sync_session().ok_or_else(invalid_link)?;
        let directory = Self {
            rpc,
            scope,
            link,
            local,
        };
        directory.require_link()?;
        Ok(directory)
    }

    /// Looks up the latest key or an exact prior revision in the current authenticated app.
    pub async fn device_key(
        &self,
        account_id: i64,
        device_id: i64,
        revision: Option<i64>,
    ) -> Result<Option<Wire2CallDeviceKey>> {
        if account_id <= 0 || device_id <= 0 || revision.is_some_and(|id| id <= 0) {
            return Err(SdkError::InvalidInput(
                "invalid call device key selector".into(),
            ));
        }
        let target = P2pDeviceTarget::new(self.local.app_id, account_id, device_id);
        let response = self.lookup_key(&target, revision).await?;
        validate_key_response(
            target,
            revision,
            response,
            crate::time::utc_now().timestamp(),
        )
    }

    /// Reads the current device's last published revision, including expired keys.
    pub async fn own_key_revision(&self) -> Result<i64> {
        validate_own_revision(self.lookup_key(&self.local, None).await?)
    }

    /// Uses the same authenticated lookup for peer proof reads and the owner's sequence.
    async fn lookup_key(
        &self,
        target: &P2pDeviceTarget,
        revision: Option<i64>,
    ) -> Result<P2pCallGetDeviceKeyResponse> {
        self.call(
            ApiMethodId::ApiP2pCallgetdevicekey,
            P2pCallGetDeviceKeyRequest {
                app_id: target.app_id,
                account_id: target.account_id,
                device_id: target.device_id,
                revision,
            },
        )
        .await
    }

    /// Sends the current device's signed key and checks the returned revision before success.
    pub(crate) async fn publish_device_key(
        &self,
        key: Wire2CallKeyPublication,
        certificate: String,
    ) -> Result<bool> {
        let parsed =
            SignedDeviceCertificate::decode(&certificate).map_err(|_| invalid_response())?;
        let claims = parsed.payload.claims();
        if claims.device_key_ref != key.device_key_ref || key.expires_at > claims.not_after {
            return Err(SdkError::Auth(
                "call key proof belongs to a different certificate or exceeds its validity".into(),
            ));
        }
        key.verify(
            &self.local,
            &claims.public_key,
            crate::time::utc_now().timestamp(),
        )?;
        let receipt: P2pCallPublishDeviceKeyResponse = self
            .call(
                ApiMethodId::ApiP2pCallpublishdevicekey,
                P2pCallPublishDeviceKeyRequest {
                    key: Some(P2pCallDeviceKeyProof {
                        app_id: self.local.app_id,
                        account_id: self.local.account_id,
                        device_id: self.local.device_id,
                        revision: key.revision,
                        expires_at: key.expires_at,
                        public_key: key.public_key.to_vec(),
                        signature: key.signature.to_vec(),
                        device_cert: certificate,
                    }),
                },
            )
            .await?;
        if receipt.revision != key.revision {
            return Err(invalid_response());
        }
        Ok(receipt.replayed)
    }

    /// Finds unexpired registrations for one account in this app, excluding the current device.
    pub async fn devices_for_account(&self, account_id: i64) -> Result<Vec<Wire2CallDevice>> {
        if account_id <= 0 {
            return Err(SdkError::InvalidInput(
                "call discovery requires one specific account".into(),
            ));
        }
        let response: P2pPeerListResponse = self
            .call(
                ApiMethodId::ApiP2pPeerlist,
                P2pPeerListRequest {
                    app_id: self.local.app_id,
                    account_id,
                    online_only: true,
                },
            )
            .await?;
        let mut devices = Vec::with_capacity(response.peers.len());
        let mut seen = HashSet::with_capacity(response.peers.len());
        for peer in response.peers {
            let endpoint = peer.endpoint.ok_or_else(invalid_response)?;
            if peer.app_id != self.local.app_id
                || peer.account_id != account_id
                || peer.device_id <= 0
                || !seen.insert(peer.device_id)
                || endpoint.endpoint_id.trim().is_empty()
            {
                return Err(invalid_response());
            }
            let target = P2pDeviceTarget::new(peer.app_id, peer.account_id, peer.device_id);
            if target != self.local {
                devices.push(Wire2CallDevice {
                    target,
                    device_name: peer.device_name,
                    relay_only: endpoint.web_relay_only,
                });
            }
        }
        tracing::debug!(
            app_id = self.local.app_id,
            devices = devices.len(),
            "discovered registered call devices"
        );
        Ok(devices)
    }

    /// Submits the Auth-signed relay-only endpoint and verifies its receipt.
    pub(crate) async fn register_relay_endpoint(
        self,
        endpoint_id: String,
        device_certificate: String,
        signature: [u8; 64],
    ) -> Result<Wire2RelayCallEndpoint> {
        let response: P2pPeerRegisterResponse = self
            .call(
                ApiMethodId::ApiP2pPeerregister,
                P2pPeerRegisterRequest {
                    peer: Some(P2pDevicePeer {
                        app_id: self.local.app_id,
                        account_id: self.local.account_id,
                        device_id: self.local.device_id,
                        endpoint: Some(P2pEndpointInfo {
                            endpoint_id: endpoint_id.clone(),
                            endpoint_ticket: RELAY_ENDPOINT_TICKET.into(),
                            web_relay_only: true,
                            ..Default::default()
                        }),
                        device_name: "Web".into(),
                        platform: "web".into(),
                        ..Default::default()
                    }),
                    ttl_seconds: REGISTRATION_TTL_SECONDS,
                    device_cert: device_certificate,
                    endpoint_sig: signature.to_vec(),
                },
            )
            .await?;
        let endpoint = response
            .endpoint
            .filter(|endpoint| {
                response.success
                    && endpoint.endpoint_id == endpoint_id
                    && endpoint.web_relay_only
                    && endpoint.endpoint_ticket == RELAY_ENDPOINT_TICKET
                    && endpoint.direct_addrs.is_empty()
                    && endpoint.relay_url.is_empty()
                    && endpoint.updated_at > 0
            })
            .ok_or_else(invalid_response)?;
        let expires_at = endpoint
            .updated_at
            .checked_add(REGISTRATION_TTL_SECONDS * 1_000)
            .ok_or_else(invalid_response)?;
        tracing::debug!(
            app_id = self.local.app_id,
            "registered Wire2 relay call endpoint"
        );
        Ok(Wire2RelayCallEndpoint {
            directory: self,
            endpoint_id,
            expires_at,
        })
    }

    /// Discards results after the original authenticated device link is replaced.
    async fn call<R: Message + Default>(
        &self,
        method: ApiMethodId,
        request: impl Message,
    ) -> Result<R> {
        self.require_link()?;
        let response = self
            .rpc
            .call_with_response(method as i32, request.encode_to_vec())
            .await;
        self.require_link()?;
        R::decode(response?.as_slice()).map_err(|_| invalid_response())
    }

    /// Checks the exact original connection before using its device identity.
    pub(crate) fn require_link(&self) -> Result<()> {
        matches_call_link(self.rpc.as_ref(), &self.scope, &self.link)
            .then_some(())
            .ok_or_else(invalid_link)
    }
}

/// A relay-only registration bound to the link that created it.
pub struct Wire2RelayCallEndpoint {
    directory: Wire2CallDirectory,
    endpoint_id: String,
    expires_at: i64,
}

impl Wire2RelayCallEndpoint {
    /// Returns the original opaque registration identifier.
    pub fn endpoint_id(&self) -> &str {
        &self.endpoint_id
    }

    /// Returns the registration expiration in Unix milliseconds.
    pub fn expires_at(&self) -> i64 {
        self.expires_at
    }

    /// Withdraws only this endpoint. False means it was already removed or replaced.
    pub async fn unregister(&self) -> Result<bool> {
        let local = &self.directory.local;
        let response: P2pPeerUnregisterResponse = self
            .directory
            .call(
                ApiMethodId::ApiP2pPeerunregister,
                P2pPeerUnregisterRequest {
                    app_id: local.app_id,
                    account_id: local.account_id,
                    device_id: local.device_id,
                    endpoint_id: self.endpoint_id.clone(),
                },
            )
            .await?;
        Ok(response.success)
    }
}

/// Keeps disconnected and replaced links outside the call directory.
fn invalid_link() -> SdkError {
    SdkError::Auth("call directory requires the original authenticated Wire2 v2 device".into())
}

/// Reports an inconsistent gateway response without exposing peer metadata.
fn invalid_response() -> SdkError {
    SdkError::SerializationError("invalid Wire2 call directory response".into())
}

/// Validates a directory reply against the requested device and signed revision.
fn validate_key_response(
    target: P2pDeviceTarget,
    revision: Option<i64>,
    response: P2pCallGetDeviceKeyResponse,
    now: i64,
) -> Result<Option<Wire2CallDeviceKey>> {
    let Some(proof) = response.key else {
        if !response.device_key_ref.is_empty() || !response.signing_public_key.is_empty() {
            return Err(invalid_response());
        }
        return Ok(None);
    };
    if (proof.app_id, proof.account_id, proof.device_id)
        != (target.app_id, target.account_id, target.device_id)
        || revision.is_some_and(|expected| expected != proof.revision)
        || proof.device_cert.is_empty()
    {
        return Err(invalid_response());
    }
    let publication = Wire2CallKeyPublication {
        device_key_ref: response.device_key_ref,
        revision: proof.revision,
        expires_at: proof.expires_at,
        public_key: proof
            .public_key
            .try_into()
            .map_err(|_| invalid_response())?,
        signature: proof.signature.try_into().map_err(|_| invalid_response())?,
    };
    let signing_public_key = response
        .signing_public_key
        .try_into()
        .map_err(|_| invalid_response())?;
    publication.verify(&target, &signing_public_key, now)?;
    Ok(Some(Wire2CallDeviceKey {
        target,
        publication,
        signing_public_key,
    }))
}

/// Reads the publication sequence from a response to the current device's lookup.
fn validate_own_revision(response: P2pCallGetDeviceKeyResponse) -> Result<i64> {
    response
        .owner_last_revision
        .filter(|head| {
            *head >= 0
                && response
                    .key
                    .as_ref()
                    .is_none_or(|key| key.revision <= *head)
        })
        .ok_or_else(invalid_response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use im_protocol::protocol::P2pCallDeviceKeyProof;

    /// Preserves the distinction between a never-published key, an expired key and no owner access.
    #[test]
    fn should_read_the_owner_sequence_even_without_a_current_proof() {
        let response = |owner_last_revision| P2pCallGetDeviceKeyResponse {
            owner_last_revision,
            ..Default::default()
        };
        assert_eq!(validate_own_revision(response(Some(0))).unwrap(), 0);
        assert_eq!(
            validate_own_revision(response(Some(i64::MAX))).unwrap(),
            i64::MAX
        );
        assert!(validate_own_revision(response(None)).is_err());
        assert!(validate_own_revision(response(Some(-1))).is_err());
        let mut behind_proof = response(Some(4));
        behind_proof.key = Some(P2pCallDeviceKeyProof {
            revision: 5,
            ..Default::default()
        });
        assert!(validate_own_revision(behind_proof).is_err());
    }

    /// Tests scope, revision and proof using the fixture shared with the Auth and browser verifiers.
    #[test]
    fn should_validate_the_signed_call_key_against_the_requested_wire2_device() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../docs/contracts/fixtures/wire2-call-device-key-proof.json"
        ))
        .unwrap();
        let number = |value: &serde_json::Value| value.as_str().unwrap().parse::<i64>().unwrap();
        let scope = &fixture["scope"];
        let target = P2pDeviceTarget::new(
            number(&scope["appId"]),
            number(&scope["userId"]),
            scope["deviceRef"].as_str().unwrap()[4..].parse().unwrap(),
        );
        let revision = number(&fixture["revision"]);
        let expires_at = number(&fixture["expiresAt"]);
        let response = P2pCallGetDeviceKeyResponse {
            key: Some(P2pCallDeviceKeyProof {
                app_id: target.app_id,
                account_id: target.account_id,
                device_id: target.device_id,
                revision,
                expires_at,
                public_key: hex::decode(fixture["publicKeyHex"].as_str().unwrap()).unwrap(),
                signature: hex::decode(fixture["signatureHex"].as_str().unwrap()).unwrap(),
                device_cert: "fixture".into(),
            }),
            device_key_ref: scope["deviceKeyRef"].as_str().unwrap().to_owned(),
            signing_public_key: hex::decode(fixture["signingPublicKeyHex"].as_str().unwrap())
                .unwrap(),
            owner_last_revision: None,
        };
        let now = expires_at - 1;
        let confirmed =
            validate_key_response(target.clone(), Some(revision), response.clone(), now)
                .unwrap()
                .unwrap();
        assert_eq!(confirmed.target, target);
        assert_eq!(confirmed.publication.revision, revision);
        assert!(
            validate_key_response(target.clone(), Some(revision + 1), response.clone(), now)
                .is_err()
        );
        assert!(validate_key_response(target.clone(), None, response.clone(), expires_at).is_err());
        let mut changed = response.clone();
        changed.key.as_mut().unwrap().public_key[0] ^= 1;
        assert!(validate_key_response(target.clone(), None, changed, now).is_err());
        assert!(validate_key_response(
            P2pDeviceTarget {
                device_id: 99,
                ..target.clone()
            },
            None,
            response.clone(),
            now
        )
        .is_err());
        assert!(validate_key_response(
            target,
            None,
            P2pCallGetDeviceKeyResponse {
                key: None,
                ..response
            },
            now
        )
        .is_err());
    }
}
