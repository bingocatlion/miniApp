//! Server instrumentation for the shared distribution host signature contract.

#[cfg(feature = "diesel-backend")]
pub(crate) use mp_kernel::host_signature::decode_query_component;
pub use mp_kernel::host_signature::{HostSignatureRequest, InvalidHostSignatureInput};

/// Sign a distribution request using the shared canonical format.
pub fn sign(
    key: &[u8; 32],
    request: &HostSignatureRequest<'_>,
) -> Result<String, InvalidHostSignatureInput> {
    let signature = mp_kernel::host_signature::sign(key, request)?;
    tracing::debug!(
        query_bytes = request.query.len(),
        request_body_bytes = request.body.len(),
        "host signature computed"
    );
    Ok(signature)
}

/// Verify a lowercase HMAC-SHA256 tag without logging signed material.
pub fn verify(
    key: &[u8; 32],
    request: &HostSignatureRequest<'_>,
    signature: &str,
) -> Result<bool, InvalidHostSignatureInput> {
    let matched = mp_kernel::host_signature::verify(key, request, signature)?;
    tracing::debug!(
        query_bytes = request.query.len(),
        request_body_bytes = request.body.len(),
        matched,
        "host signature checked"
    );
    Ok(matched)
}
