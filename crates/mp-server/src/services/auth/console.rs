//! Audience-bound platform console access credentials.

use std::sync::Arc;

use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use mp_kernel::{clock::Clock, ids::PublicIdKind};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{config::ConsoleJwtConfig, errors::ErrorCode};

const ISSUER: &str = "mp-platform";

/// URL areas that issue independent credentials.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audience {
    #[serde(rename = "mp-dev")]
    Dev,
    #[serde(rename = "mp-tenant")]
    Tenant,
    #[serde(rename = "mp-ops")]
    Ops,
}

impl Audience {
    /// Resolves a console prefix at a complete path segment.
    pub fn from_path_prefix(path: &str) -> Option<Self> {
        match path.strip_prefix("/api/v1/")?.split('/').next()? {
            "dev" => Some(Self::Dev),
            "tenant" => Some(Self::Tenant),
            "admin" => Some(Self::Ops),
            _ => None,
        }
    }

    /// Returns the audience wire value.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "mp-dev",
            Self::Tenant => "mp-tenant",
            Self::Ops => "mp-ops",
        }
    }

    /// Returns the maximum access lifetime in seconds.
    pub const fn access_ttl_seconds(self) -> i64 {
        match self {
            Self::Dev | Self::Tenant => 3600,
            Self::Ops => 1800,
        }
    }

    /// Returns the account class admitted to the audience.
    pub(crate) const fn account_kind(self) -> AccountKind {
        match self {
            Self::Dev => AccountKind::Developer,
            Self::Tenant => AccountKind::TenantStaff,
            Self::Ops => AccountKind::Operator,
        }
    }
}

/// Account class stored in `public.users`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Developer,
    TenantStaff,
    Operator,
}

#[cfg(feature = "diesel-backend")]
impl AccountKind {
    /// Returns the class persisted in the platform account directory.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Developer => "developer",
            Self::TenantStaff => "tenant_staff",
            Self::Operator => "operator",
        }
    }
}

/// Scope of the console session that the access token represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsoleIdentity {
    pub tenant_id: Uuid,
    pub user_id: i64,
    pub public_id: Uuid,
    pub session_id: Uuid,
    pub kind: AccountKind,
    pub mfa: bool,
}

/// Current account settings returned by a session authority after validating a JWT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleSessionAccess {
    pub locale: Option<String>,
    pub mfa_restricted: bool,
}

/// A pending authenticator and recovery codes protected for storage until confirmation.
#[cfg(all(feature = "diesel-backend", feature = "redis-cache"))]
#[derive(Serialize, Deserialize)]
pub(crate) struct PendingConsoleEnrollment {
    pub challenge_id: Uuid,
    pub secret_enc: Vec<u8>,
    pub recovery_hashes: Vec<String>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

impl ConsoleIdentity {
    /// Checks the signed account class, usable identifiers and system-tenant boundary.
    pub(crate) fn validate(&self, audience: Audience) -> Result<(), ErrorCode> {
        if self.kind != audience.account_kind()
            || self.tenant_id.is_nil() != (audience == Audience::Ops)
            || self.public_id.is_nil()
            || self.session_id.is_nil()
            || self.user_id <= 0
        {
            return Err(ErrorCode::TokenInvalid);
        }
        Ok(())
    }
}

/// The wire token class of a console JWT.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TokenType {
    Access,
}

/// The signed console identity and lifetime.
#[derive(Serialize, Deserialize)]
struct Claims {
    iss: String,
    jti: Uuid,
    sub: String,
    uid: i64,
    tenant_id: Uuid,
    aud: Audience,
    kind: AccountKind,
    sid: Uuid,
    mfa: bool,
    exp: i64,
    iat: i64,
    token_type: TokenType,
}

/// Prepares both keys and the decode policy for one audience.
struct SigningKey {
    encoding: EncodingKey,
    decoding: DecodingKey,
    validation: Validation,
}

impl SigningKey {
    /// Pins the issuer, algorithm and audience. Time is checked with the injected clock.
    fn new(audience: Audience, secret: &str) -> Self {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.set_required_spec_claims(&["exp", "iss", "aud", "sub"]);
        validation.set_issuer(&[ISSUER]);
        validation.set_audience(&[audience.as_str()]);
        validation.validate_exp = false;
        Self {
            encoding: EncodingKey::from_secret(secret.as_bytes()),
            decoding: DecodingKey::from_secret(secret.as_bytes()),
            validation,
        }
    }
}

/// Signs and validates console JWTs independently of refresh-session storage.
pub struct ConsoleJwt {
    dev: SigningKey,
    tenant: SigningKey,
    ops: SigningKey,
    clock: Arc<dyn Clock>,
}

impl ConsoleJwt {
    /// Loads an independently configured signing key for each audience.
    pub fn from_config(
        config: &ConsoleJwtConfig,
        clock: Arc<dyn Clock>,
    ) -> Result<Option<Self>, config::ConfigError> {
        Ok(config.signing_keys()?.map(|[dev, tenant, ops]| Self {
            dev: SigningKey::new(Audience::Dev, dev),
            tenant: SigningKey::new(Audience::Tenant, tenant),
            ops: SigningKey::new(Audience::Ops, ops),
            clock,
        }))
    }

    /// Uses the serving audience to select a key before reading any claims.
    fn key(&self, audience: Audience) -> &SigningKey {
        match audience {
            Audience::Dev => &self.dev,
            Audience::Tenant => &self.tenant,
            Audience::Ops => &self.ops,
        }
    }

    /// Signs a short-lived access credential for a persisted session.
    pub fn issue_access(
        &self,
        audience: Audience,
        identity: &ConsoleIdentity,
    ) -> Result<String, ErrorCode> {
        identity.validate(audience)?;
        let iat = self.clock.now().timestamp();
        let claims = Claims {
            iss: ISSUER.into(),
            jti: Uuid::new_v4(),
            sub: PublicIdKind::EndUser.encode(identity.public_id.as_u128()),
            uid: identity.user_id,
            tenant_id: identity.tenant_id,
            aud: audience,
            kind: identity.kind,
            sid: identity.session_id,
            mfa: identity.mfa,
            exp: iat + audience.access_ttl_seconds(),
            iat,
            token_type: TokenType::Access,
        };
        encode(
            &Header::new(Algorithm::HS256),
            &claims,
            &self.key(audience).encoding,
        )
        .map_err(|_| ErrorCode::General)
    }

    /// Verifies the signature and recovers the identity before checking session authority.
    pub(crate) fn validate_access(
        &self,
        audience: Audience,
        token: &str,
    ) -> Result<ConsoleIdentity, ErrorCode> {
        let key = self.key(audience);
        let claims = decode::<Claims>(token, &key.decoding, &key.validation)
            .map_err(|_| ErrorCode::TokenInvalid)?
            .claims;
        let identity = ConsoleIdentity {
            tenant_id: claims.tenant_id,
            user_id: claims.uid,
            public_id: PublicIdKind::EndUser
                .decode(&claims.sub)
                .map(Uuid::from_u128)
                .ok_or(ErrorCode::TokenInvalid)?,
            session_id: claims.sid,
            kind: claims.kind,
            mfa: claims.mfa,
        };
        identity.validate(audience)?;
        let now = self.clock.now().timestamp();
        let lifetime = claims
            .exp
            .checked_sub(claims.iat)
            .ok_or(ErrorCode::TokenInvalid)?;
        if claims.jti.is_nil()
            || claims.iat > now
            || !(1..=audience.access_ttl_seconds()).contains(&lifetime)
        {
            return Err(ErrorCode::TokenInvalid);
        }
        if claims.exp <= now {
            return Err(ErrorCode::TokenExpired);
        }
        Ok(identity)
    }
}
