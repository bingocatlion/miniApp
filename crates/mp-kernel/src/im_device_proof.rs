//! Canonical proof binding a platform device session to the SDK's Wire2 static key.

const DOMAIN: &[u8] = b"mp-im:wire2-device-key:v1\0";

/// Constructs the Ed25519 signing input from the full bearer digest and Noise public key.
pub fn signing_input(device_session_digest: &[u8; 32], noise_public_key: &[u8; 32]) -> Vec<u8> {
    let mut input = Vec::with_capacity(DOMAIN.len() + 64);
    input.extend_from_slice(DOMAIN);
    input.extend_from_slice(device_session_digest);
    input.extend_from_slice(noise_public_key);
    input
}
