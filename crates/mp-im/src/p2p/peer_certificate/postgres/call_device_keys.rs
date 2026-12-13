//! Publishes and reads signed call device keys through the live PostgreSQL authority.

use diesel::sql_types::Nullable;
use im_protocol::{
    protocol::{
        P2pCallDeviceKeyProof, P2pCallGetDeviceKeyRequest, P2pCallGetDeviceKeyResponse,
        P2pCallPublishDeviceKeyResponse,
    },
    wire2::control::error_code,
    ProtocolError,
};
use mp_kernel::im_call_device_key_proof::{CallDeviceKeyOwner, CallDeviceKeyStatement};

use super::*;

#[derive(QueryableByName)]
struct StoredCallKey {
    #[diesel(sql_type = BigInt)]
    revision: i64,
    #[diesel(sql_type = BigInt)]
    expires_at: i64,
    #[diesel(sql_type = Binary)]
    public_key: Vec<u8>,
    #[diesel(sql_type = Binary)]
    signature: Vec<u8>,
    #[diesel(sql_type = Text)]
    certificate: String,
}

#[derive(QueryableByName)]
struct OwnCallKeyRevision {
    #[diesel(sql_type = Nullable<BigInt>)]
    revision: Option<i64>,
}

struct VerifiedCallKeyIdentity {
    device_key_id: Uuid,
    device_key_ref: String,
    signing_public_key: [u8; 32],
}

impl PostgresPeerRegistrationAuthority {
    /// Publishes a signed key only for the device owning the authenticated Wire2 link.
    pub async fn publish_call_device_key(
        &self,
        context: &RpcContext,
        key: P2pCallDeviceKeyProof,
    ) -> ProtocolResult<P2pCallPublishDeviceKeyResponse> {
        let scope =
            PeerCertificateScope::from_context(context, key.app_id, key.account_id, key.device_id)?;
        if context.user_id() != Some(scope.account) || context.device_id() != scope.device {
            return Err(denied());
        }
        let now = self.clock.now();
        let revision = key.revision;
        let result = self.read(move |connection| {
            tenancy::run_for_tenant(connection, scope.tenant, |connection| {
                #[derive(QueryableByName)]
                struct PublishResult {
                    #[diesel(sql_type = Text)]
                    outcome: String,
                }
                let Some(identity) = validate_call_key(connection, scope, &key, now)? else {
                    return Ok("denied".into());
                };
                Ok(diesel::sql_query(
                    "SELECT mp_im.publish_call_device_key($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) AS outcome",
                )
                .bind::<SqlUuid, _>(scope.tenant)
                .bind::<BigInt, _>(scope.app)
                .bind::<BigInt, _>(scope.account)
                .bind::<BigInt, _>(scope.device)
                .bind::<SqlUuid, _>(identity.device_key_id)
                .bind::<BigInt, _>(key.revision)
                .bind::<BigInt, _>(key.expires_at)
                .bind::<Binary, _>(&key.public_key)
                .bind::<Binary, _>(&key.signature)
                .bind::<Text, _>(&key.device_cert)
                .bind::<Timestamptz, _>(now)
                .get_result::<PublishResult>(connection)?.outcome)
            })
        }).await?;
        tracing::debug!(app_id = scope.app, outcome = %result, "call device key publication checked");
        match result.as_str() {
            "published" | "replayed" => Ok(P2pCallPublishDeviceKeyResponse {
                revision,
                replayed: result == "replayed",
            }),
            "denied" => Err(denied()),
            "conflict" => Err(ProtocolError::RpcError {
                code: error_code::VALIDATION_FAILED,
                message: "CALL_DEVICE_KEY_REVISION_CONFLICT".into(),
            }),
            _ => Err(unavailable("call device key publication")),
        }
    }

    /// Reads the current or specified revision and revalidates both devices before it leaves the gateway.
    pub async fn get_call_device_key(
        &self,
        context: &RpcContext,
        request: P2pCallGetDeviceKeyRequest,
    ) -> ProtocolResult<P2pCallGetDeviceKeyResponse> {
        let scope = PeerCertificateScope::from_context(
            context,
            request.app_id,
            request.account_id,
            request.device_id,
        )?;
        if scope.account <= 0
            || scope.device <= 0
            || request.revision.is_some_and(|revision| revision <= 0)
        {
            return Err(ProtocolError::RpcError {
                code: error_code::VALIDATION_FAILED,
                message: "A specific call device and valid revision are required".into(),
            });
        }
        let requester = context.user_id().filter(|id| *id > 0).ok_or_else(denied)?;
        let requester_device = context.device_id();
        if requester_device <= 0 {
            return Err(denied());
        }
        let now = self.clock.now();
        let response = self.read(move |connection| {
            tenancy::run_for_tenant(connection, scope.tenant, |connection| {
                #[derive(QueryableByName)]
                struct Requester {
                    #[diesel(sql_type = Bool)]
                    active: bool,
                }
                let active = diesel::sql_query(
                    "SELECT EXISTS(SELECT FROM mp_im.peer_certificate_binding($1,$2,$3,$4)) AS active",
                )
                .bind::<SqlUuid, _>(scope.tenant)
                .bind::<BigInt, _>(scope.app)
                .bind::<BigInt, _>(requester)
                .bind::<BigInt, _>(requester_device)
                .get_result::<Requester>(connection)?.active;
                if !active {
                    return Ok(P2pCallGetDeviceKeyResponse::default());
                }
                let row = diesel::sql_query("SELECT * FROM mp_im.read_call_device_key($1,$2,$3,$4,$5,$6)")
                    .bind::<SqlUuid, _>(scope.tenant)
                    .bind::<BigInt, _>(scope.app)
                    .bind::<BigInt, _>(scope.account)
                    .bind::<BigInt, _>(scope.device)
                    .bind::<Nullable<BigInt>, _>(request.revision)
                    .bind::<Timestamptz, _>(now)
                    .get_result::<StoredCallKey>(connection).optional()?;
                let mut response = P2pCallGetDeviceKeyResponse::default();
                if let Some(row) = row {
                    let key = P2pCallDeviceKeyProof {
                        app_id: scope.app, account_id: scope.account, device_id: scope.device, revision: row.revision,
                        expires_at: row.expires_at, public_key: row.public_key, signature: row.signature, device_cert: row.certificate,
                    };
                    if let Some(identity) = validate_call_key(connection, scope, &key, now)? {
                        response.key = Some(key);
                        response.device_key_ref = identity.device_key_ref;
                        response.signing_public_key = identity.signing_public_key.to_vec();
                    }
                }
                // Query after reading the key so a concurrent publication can only advance the sequence.
                if requester == scope.account && requester_device == scope.device && request.revision.is_none() {
                    let head = diesel::sql_query("SELECT mp_im.read_own_call_key_revision($1,$2,$3,$4) AS revision")
                        .bind::<SqlUuid, _>(scope.tenant)
                        .bind::<BigInt, _>(scope.app)
                        .bind::<BigInt, _>(scope.account)
                        .bind::<BigInt, _>(scope.device)
                        .get_result::<OwnCallKeyRevision>(connection)?;
                    let Some(revision) = head.revision else { return Ok(P2pCallGetDeviceKeyResponse::default()); };
                    response.owner_last_revision = Some(revision);
                }
                Ok(response)
            })
        }).await?;
        tracing::debug!(
            app_id = scope.app,
            found = response.key.is_some(),
            "call device key lookup checked"
        );
        Ok(response)
    }
}

/// Binds the call key statement to the validated Auth certificate before using its public claims.
fn validate_call_key(
    connection: &mut PgConnection,
    scope: PeerCertificateScope,
    key: &P2pCallDeviceKeyProof,
    now: DateTime<Utc>,
) -> Result<Option<VerifiedCallKeyIdentity>, PeerCertificateStoreError> {
    let (Ok(public_key), Ok(signature)) = (
        key.public_key.as_slice().try_into(),
        key.signature.as_slice().try_into(),
    ) else {
        return Ok(None);
    };
    let mut identity = None;
    let allowed = validate_certificate(connection, scope, &key.device_cert, now, |verified| {
        let claims = verified.claims();
        let Some(id) = PublicIdKind::DeviceKey.decode(&claims.device_key_ref) else {
            return false;
        };
        let owner = CallDeviceKeyOwner {
            app_id: scope.app,
            account_id: scope.account,
            device_id: scope.device,
            device_key_ref: &claims.device_key_ref,
        };
        let statement = CallDeviceKeyStatement {
            owner,
            revision: key.revision,
            expires_at: key.expires_at,
            public_key,
        };
        if statement
            .verify(owner, verified, now.timestamp(), signature)
            .is_err()
        {
            return false;
        }
        identity = Some(VerifiedCallKeyIdentity {
            device_key_id: Uuid::from_u128(id),
            device_key_ref: claims.device_key_ref.clone(),
            signing_public_key: claims.public_key,
        });
        true
    })?;
    Ok(identity.filter(|_| allowed))
}
