//! Platform device authentication over a native peer connection.

use std::{collections::HashMap, sync::Arc};

use iroh::endpoint::{Connection, RecvStream, SendStream};
use mp_kernel::device_certificate::{
    signing_key_id, SignedDeviceCertificate, VerifiedDeviceCertificate,
};
use rand::{rngs::OsRng, RngCore};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    device_session::DeviceSigner,
    errors::{Result, SdkError},
};

const MAX_FRAME_BYTES: usize = 4096;
const EXPORT_LABEL: &[u8] = b"EXPORTER-mp-p2p/1";
const PROOF_DOMAIN: &[u8] = b"mp-p2p/1/device-proof\0";

/// A platform certificate, its local signing port and trusted platform issuer keys.
pub struct P2pCertificateIdentity {
    wire: String,
    signer: Arc<dyn DeviceSigner>,
    issuers: HashMap<String, [u8; 32]>,
    tenant: String,
    host: String,
}

impl P2pCertificateIdentity {
    /// Verifies the device certificate with public keys from the trusted platform issuer.
    pub fn new(
        wire: String,
        signer: Arc<dyn DeviceSigner>,
        issuer_keys: Vec<[u8; 32]>,
    ) -> Result<Self> {
        let certificate = decode_certificate(&wire)?;
        let claims = certificate.payload.claims();
        let identity = Self {
            wire,
            signer,
            issuers: issuer_keys
                .into_iter()
                .map(|key| (signing_key_id(&key), key))
                .collect(),
            tenant: claims.tenant_ref.clone(),
            host: claims.host_ref.clone(),
        };
        let verified = identity.verify_certificate(&certificate)?;
        if verified.claims().public_key != identity.signer.public_key() {
            return Err(authentication_failed());
        }
        Ok(identity)
    }

    /// Checks signature, validity and host scope for a presented certificate.
    fn verify_certificate<'a>(
        &self,
        certificate: &'a SignedDeviceCertificate,
    ) -> Result<VerifiedDeviceCertificate<'a>> {
        let key = self
            .issuers
            .get(&certificate.payload.claims().kid)
            .ok_or_else(authentication_failed)?;
        certificate
            .verify(
                key,
                &self.tenant,
                &self.host,
                crate::time::utc_now().timestamp(),
            )
            .map_err(|_| authentication_failed())
    }

    /// Signs the current channel's role-specific challenge with the enrolled device.
    async fn sign(&self, proof: &Proof, role: Role) -> Result<Vec<u8>> {
        let local = decode_certificate(&self.wire)?;
        self.verify_certificate(&local)?;
        self.signer
            .sign(&proof.signing_input(role))
            .await
            .map(|signature| signature.to_vec())
            .map_err(|_| authentication_failed())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    certificate: String,
    nonce: [u8; 32],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    challenge: Challenge,
    signature: Vec<u8>,
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum Role {
    Initiator = 1,
    Responder = 2,
}

struct Proof {
    channel: [u8; 32],
    initiator_nonce: [u8; 32],
    responder_nonce: [u8; 32],
    initiator_certificate: [u8; 32],
    responder_certificate: [u8; 32],
}

impl Proof {
    /// Binds both challenges and certificates to this specific QUIC connection.
    fn new(connection: &Connection, initiator: &Challenge, responder: &Challenge) -> Result<Self> {
        let mut channel = [0; 32];
        connection
            .export_keying_material(&mut channel, EXPORT_LABEL, &[])
            .map_err(|_| authentication_failed())?;
        Ok(Self {
            channel,
            initiator_nonce: initiator.nonce,
            responder_nonce: responder.nonce,
            initiator_certificate: Sha256::digest(initiator.certificate.as_bytes()).into(),
            responder_certificate: Sha256::digest(responder.certificate.as_bytes()).into(),
        })
    }

    /// Encodes fixed-width fields and the role to separate the two device proofs.
    fn signing_input(&self, role: Role) -> Vec<u8> {
        [
            PROOF_DOMAIN,
            &[role as u8],
            &self.channel,
            &self.initiator_nonce,
            &self.responder_nonce,
            &self.initiator_certificate,
            &self.responder_certificate,
        ]
        .concat()
    }

    /// Verifies that this challenge was signed by the certified device on this link.
    fn verify(
        &self,
        peer: &VerifiedDeviceCertificate<'_>,
        role: Role,
        signature: &[u8],
    ) -> Result<()> {
        peer.verify_possession(
            &self.signing_input(role),
            signature.try_into().map_err(|_| authentication_failed())?,
        )
        .map_err(|_| authentication_failed())
    }
}

/// Authenticates a direct peer before opening the first outbound payload stream.
pub(super) async fn initiate(
    connection: &Connection,
    local: &P2pCertificateIdentity,
) -> Result<()> {
    let (mut send, mut receive) = connection
        .open_bi()
        .await
        .map_err(|_| authentication_failed())?;
    let challenge = Challenge {
        certificate: local.wire.clone(),
        nonce: nonce()?,
    };
    send_frame(&mut send, &challenge).await?;
    let answer: Answer = receive_frame(&mut receive).await?;
    let certificate = decode_certificate(&answer.challenge.certificate)?;
    let peer = local.verify_certificate(&certificate)?;
    let proof = Proof::new(connection, &challenge, &answer.challenge)?;
    proof.verify(&peer, Role::Responder, &answer.signature)?;
    send_frame(&mut send, &local.sign(&proof, Role::Initiator).await?).await?;
    send.finish().map_err(|_| authentication_failed())?;
    if receive_frame::<bool>(&mut receive).await? {
        Ok(())
    } else {
        Err(authentication_failed())
    }
}

/// Verifies the joining device and acknowledges it before any payload is read.
pub(super) async fn accept(connection: &Connection, local: &P2pCertificateIdentity) -> Result<()> {
    let (mut send, mut receive) = connection
        .accept_bi()
        .await
        .map_err(|_| authentication_failed())?;
    let challenge: Challenge = receive_frame(&mut receive).await?;
    let certificate = decode_certificate(&challenge.certificate)?;
    let peer = local.verify_certificate(&certificate)?;
    let response = Challenge {
        certificate: local.wire.clone(),
        nonce: nonce()?,
    };
    let proof = Proof::new(connection, &challenge, &response)?;
    let answer = Answer {
        challenge: response,
        signature: local.sign(&proof, Role::Responder).await?,
    };
    send_frame(&mut send, &answer).await?;
    let signature: Vec<u8> = receive_frame(&mut receive).await?;
    proof.verify(&peer, Role::Initiator, &signature)?;
    send_frame(&mut send, &true).await?;
    send.finish().map_err(|_| authentication_failed())
}

/// Generates a fresh challenge without depending on an application clock.
fn nonce() -> Result<[u8; 32]> {
    let mut nonce = [0; 32];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| authentication_failed())?;
    Ok(nonce)
}

/// Encodes one bounded message on the authentication stream.
async fn send_frame(stream: &mut SendStream, frame: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(frame).map_err(|_| authentication_failed())?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(authentication_failed());
    }
    stream
        .write_all(&(bytes.len() as u16).to_be_bytes())
        .await
        .map_err(|_| authentication_failed())?;
    stream
        .write_all(&bytes)
        .await
        .map_err(|_| authentication_failed())
}

/// Rejects oversized frames before reading or allocating their payload.
async fn receive_frame<T: DeserializeOwned>(stream: &mut RecvStream) -> Result<T> {
    let mut length = [0; 2];
    stream
        .read_exact(&mut length)
        .await
        .map_err(|_| authentication_failed())?;
    let length = usize::from(u16::from_be_bytes(length));
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(authentication_failed());
    }
    let mut bytes = vec![0; length];
    stream
        .read_exact(&mut bytes)
        .await
        .map_err(|_| authentication_failed())?;
    serde_json::from_slice(&bytes).map_err(|_| authentication_failed())
}

/// Parses a certificate without logging its contents.
fn decode_certificate(wire: &str) -> Result<SignedDeviceCertificate> {
    SignedDeviceCertificate::decode(wire).map_err(|_| authentication_failed())
}

/// Returns a stable failure without disclosing certificate or challenge data.
fn authentication_failed() -> SdkError {
    SdkError::Auth("P2P device authentication failed".into())
}
