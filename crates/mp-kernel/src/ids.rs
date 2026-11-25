//! Opaque bearer token generation and storage digests.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::fmt;
use zeroize::Zeroizing;

/// Credential families that use the platform's opaque token format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenPrefix {
    ConsoleRefresh,
    DeviceSession,
    Manifest,
    LaunchTicket,
    HostUser,
}

impl TokenPrefix {
    /// Return the wire prefix for this credential family.
    const fn as_str(self) -> &'static str {
        match self {
            Self::ConsoleRefresh => "mpcr_",
            Self::DeviceSession => "mpdv_",
            Self::Manifest => "mpmt_",
            Self::LaunchTicket => "mplt_",
            Self::HostUser => "mphu_",
        }
    }
}

/// The system random source could not generate a fresh credential.
#[derive(Debug, thiserror::Error)]
#[error("opaque token generation failed")]
pub struct TokenGenerationError;

/// An opaque bearer credential. Use [`Self::expose`] only at the response boundary.
pub struct OpaqueToken(Zeroizing<String>);

impl fmt::Debug for OpaqueToken {
    /// Redact bearer material when credentials are included in debug context.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpaqueToken([REDACTED])")
    }
}

impl OpaqueToken {
    /// Generate a credential in the selected family.
    ///
    /// ```
    /// use mp_kernel::ids::{OpaqueToken, TokenPrefix};
    ///
    /// let token = OpaqueToken::generate(TokenPrefix::Manifest)?;
    /// let storage_key = token.hash();
    /// assert_eq!(storage_key.len(), 32);
    /// assert!(token.expose().starts_with("mpmt_"));
    /// # Ok::<(), mp_kernel::ids::TokenGenerationError>(())
    /// ```
    pub fn generate(prefix: TokenPrefix) -> Result<Self, TokenGenerationError> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        SystemRandom::new()
            .fill(bytes.as_mut_slice())
            .map_err(|_| TokenGenerationError)?;
        // A 32-byte input encodes to 43 base64url characters without padding.
        let prefix = prefix.as_str();
        let mut encoded = Zeroizing::new(String::with_capacity(prefix.len() + 43));
        encoded.push_str(prefix);
        URL_SAFE_NO_PAD.encode_string(bytes.as_slice(), &mut encoded);
        Ok(Self(encoded))
    }

    /// Borrow the encoded bearer credential for delivery to the authorized caller.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Return the SHA-256 storage key for the complete wire credential.
    pub fn hash(&self) -> [u8; 32] {
        Sha256::digest(self.expose().as_bytes()).into()
    }

    /// Hash a presented wire credential only when it has the canonical encoding for its family.
    pub fn presented_hash(prefix: TokenPrefix, presented: &str) -> Option<[u8; 32]> {
        let payload = presented.strip_prefix(prefix.as_str())?;
        if payload.len() != 43 {
            return None;
        }
        let mut decoded = Zeroizing::new([0_u8; 32]);
        let len = URL_SAFE_NO_PAD
            .decode_slice(payload, decoded.as_mut_slice())
            .ok()?;
        (len == decoded.len()).then(|| Sha256::digest(presented.as_bytes()).into())
    }
}

#[cfg(test)]
mod tests {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use zeroize::Zeroizing;

    use super::{OpaqueToken, TokenPrefix};

    /// Every family uses a distinct prefix and 32 bytes of unpadded base64url data.
    #[test]
    fn should_generate_a_canonical_token_for_each_family() {
        let format = regex::Regex::new(r"^mp(cr|dv|mt|lt|hu)_[A-Za-z0-9_-]{43}$").unwrap();
        for (family, prefix) in [
            (TokenPrefix::ConsoleRefresh, "mpcr_"),
            (TokenPrefix::DeviceSession, "mpdv_"),
            (TokenPrefix::Manifest, "mpmt_"),
            (TokenPrefix::LaunchTicket, "mplt_"),
            (TokenPrefix::HostUser, "mphu_"),
        ] {
            let token = OpaqueToken::generate(family).unwrap();
            assert!(format.is_match(token.expose()));
            let encoded = token.expose().strip_prefix(prefix).unwrap();
            assert_eq!(URL_SAFE_NO_PAD.decode(encoded).unwrap().len(), 32);
            let next = OpaqueToken::generate(family).unwrap();
            assert!(token.expose() != next.expose());
        }
    }

    /// The storage digest includes the prefix and remains stable across reads.
    #[test]
    fn should_hash_the_complete_encoded_token() {
        let token = OpaqueToken(Zeroizing::new(format!("mpmt_{}", "A".repeat(43))));
        let expected = "ed751495a61feb433a43fd2b57a7a2592963f0128e242365990aec484ae0776d";
        let digest = token.hash();
        assert_eq!(hex::encode(digest), expected);
        assert_eq!(token.hash(), digest);
    }

    /// Debug output contains only the redaction marker.
    #[test]
    fn should_redact_the_token_in_debug_output() {
        let token = OpaqueToken::generate(TokenPrefix::Manifest).unwrap();
        let debug = format!("{token:?}");
        assert!(!debug.contains(token.expose()));
        assert_eq!(debug, "OpaqueToken([REDACTED])");
    }
}
