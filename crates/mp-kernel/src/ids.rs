//! Public entity references and opaque bearer credentials.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::fmt;
use zeroize::Zeroizing;

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const PUBLIC_ID_DIGITS: usize = 26;

/// The entity family addressed by a prefixed UUID reference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublicIdKind {
    Tenant,
    DeveloperOrg,
    EndUser,
    Host,
    DeviceKey,
    /// The public identifier of a mini-app.
    MiniApp,
    /// The public identifier of a mini-app version.
    Version,
    /// The public identifier of a mini-app release.
    Release,
    /// The public identifier of a platform file.
    File,
    ImConversation,
}

impl PublicIdKind {
    /// Returns the wire prefix reserved for the entity family.
    const fn prefix(self) -> &'static str {
        match self {
            Self::Tenant => "mp_tnt_",
            Self::DeveloperOrg => "mp_org_",
            Self::EndUser => "mp_usr_",
            Self::Host => "mp_host_",
            Self::DeviceKey => "mp_dk_",
            Self::MiniApp => "mp_app_",
            Self::Version => "mp_ver_",
            Self::Release => "mp_rel_",
            Self::File => "mp_file_",
            Self::ImConversation => "conv_",
        }
    }

    /// Encodes a UUID's unsigned 128-bit value as a canonical public reference.
    ///
    /// ```
    /// use mp_kernel::ids::PublicIdKind;
    ///
    /// let uuid = 0x019a53e9_f7db_78dd_8032_e2dd899883ff;
    /// let user_ref = PublicIdKind::EndUser.encode(uuid);
    /// assert_eq!(user_ref, "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ");
    /// assert_eq!(PublicIdKind::EndUser.decode(&user_ref), Some(uuid));
    /// ```
    pub fn encode(self, mut uuid: u128) -> String {
        let mut encoded = [b'0'; PUBLIC_ID_DIGITS];
        for digit in encoded.iter_mut().rev() {
            *digit = CROCKFORD[(uuid & 31) as usize];
            uuid >>= 5;
        }
        let mut reference = String::with_capacity(self.prefix().len() + PUBLIC_ID_DIGITS);
        reference.push_str(self.prefix());
        reference.push_str(std::str::from_utf8(&encoded).expect("Crockford alphabet is ASCII"));
        reference
    }

    /// Decodes a canonical public reference of this family into its UUID bits.
    pub fn decode(self, reference: &str) -> Option<u128> {
        let encoded = reference.strip_prefix(self.prefix())?;
        if encoded.len() != PUBLIC_ID_DIGITS {
            return None;
        }
        let mut uuid = 0_u128;
        for digit in encoded.bytes() {
            let value = CROCKFORD.iter().position(|&ch| ch == digit)?;
            uuid = uuid.checked_mul(32)?.checked_add(value as u128)?;
        }
        Some(uuid)
    }
}

/// Credential families that use the platform's opaque token format.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenPrefix {
    ConsoleRefresh,
    AccessToken,
    AuthorizationCode,
    RefreshToken,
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
            Self::AccessToken => "mpat_",
            Self::AuthorizationCode => "mpac_",
            Self::RefreshToken => "mprt_",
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

    use super::{OpaqueToken, PublicIdKind, TokenPrefix};

    /// Golden vectors preserve UUID order, zero padding and the existing host encoding.
    #[test]
    fn should_round_trip_public_ids_with_exact_crockford_encoding() {
        let fixtures = [
            (0, "00000000000000000000000000"),
            (1, "00000000000000000000000001"),
            (
                0x019a53e9_f7db_78dd_8032_e2dd899883ff,
                "01K99YKXYVF3ER0CQ2VP4SH0ZZ",
            ),
            (u128::MAX, "7ZZZZZZZZZZZZZZZZZZZZZZZZZ"),
        ];
        for (uuid, encoded) in fixtures {
            for (kind, prefix) in [
                (PublicIdKind::Tenant, "mp_tnt_"),
                (PublicIdKind::DeveloperOrg, "mp_org_"),
                (PublicIdKind::EndUser, "mp_usr_"),
                (PublicIdKind::Host, "mp_host_"),
                (PublicIdKind::DeviceKey, "mp_dk_"),
                (PublicIdKind::Release, "mp_rel_"),
                (PublicIdKind::File, "mp_file_"),
            ] {
                let reference = kind.encode(uuid);
                assert_eq!(reference, format!("{prefix}{encoded}"));
                assert_eq!(kind.decode(&reference), Some(uuid));
            }
        }
    }

    /// Release references do not resolve as versions, even for the same UUID.
    #[test]
    fn should_distinguish_release_references_from_version_references() {
        let release = PublicIdKind::Release.encode(u128::MAX);
        let version = PublicIdKind::Version.encode(u128::MAX);
        assert_eq!(PublicIdKind::Version.decode(&release), None);
        assert_eq!(PublicIdKind::Release.decode(&version), None);
        assert_eq!(PublicIdKind::Release.decode(&release.to_lowercase()), None);
    }

    /// Each public reference has a single spelling and stays within the given entity family.
    #[test]
    fn should_reject_noncanonical_and_cross_family_public_ids() {
        for invalid in [
            "mp_host_01K99YKXYVF3ER0CQ2VP4SH0ZZ",
            "019a53e9-f7db-78dd-8032-e2dd899883ff",
            "mp_usr_01k99ykxyvf3er0cq2vp4sh0zz",
            "mp_usr_O1K99YKXYVF3ER0CQ2VP4SH0ZZ",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZI",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZL",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZU",
            "mp_usr_80000000000000000000000000",
            "mp_usr_1",
            "mp_usr_001K99YKXYVF3ER0CQ2VP4SH0ZZ",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0ZZ ",
            "mp_usr_01K99YKXYVF3ER0CQ2VP4SH0Zé",
        ] {
            assert_eq!(PublicIdKind::EndUser.decode(invalid), None, "{invalid}");
        }
    }

    /// Every family uses a distinct prefix and 32 bytes of unpadded base64url data.
    #[test]
    fn should_generate_a_canonical_token_for_each_family() {
        let format = regex::Regex::new(r"^mp(cr|at|ac|rt|dv|mt|lt|hu)_[A-Za-z0-9_-]{43}$").unwrap();
        for (family, prefix) in [
            (TokenPrefix::ConsoleRefresh, "mpcr_"),
            (TokenPrefix::AccessToken, "mpat_"),
            (TokenPrefix::AuthorizationCode, "mpac_"),
            (TokenPrefix::RefreshToken, "mprt_"),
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
