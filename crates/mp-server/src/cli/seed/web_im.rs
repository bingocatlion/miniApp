//! Local native account fixture for the independent browser client.

use super::*;
use crate::repository::diesel_impl::host_app::RedactedBind;
use argon2::{password_hash::SaltString, Argon2, PasswordHasher};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use rand::RngCore;

const DOMAIN: &str = "standalone-web-im.demo.invalid";
const PROFILE: &str = "standalone-web-im-v1";
const HOST_NAME: &str = "Standalone Web IM";

#[derive(Serialize)]
struct WebReceipt {
    tenant_ref: String,
    host_ref: String,
    host_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_signing_key_hex: Option<String>,
    auth_issuer: &'static str,
    app_id: i64,
    users: Vec<WebUser>,
}

#[derive(Serialize)]
struct WebUser {
    login_id: String,
    user_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

#[derive(QueryableByName)]
struct NativeAccount {
    #[diesel(sql_type = Text)]
    user_ref: String,
    #[diesel(sql_type = Bool)]
    usable: bool,
}

struct WebIdentity {
    tenant: SeedTenant,
    host: SeedHost,
    users: Vec<WebUser>,
    key: Option<ExistingKey>,
}

/// Provisions a development-only browser host without changing the sample-app fixture.
pub(super) async fn execute(cli_mode: &str) -> Result<(), Box<dyn std::error::Error>> {
    if seed_mode(cli_mode, std::env::var_os("RUN_MODE").as_deref())? != "development" {
        return Err(
            SeedError::Setup("standalone Web IM seed requires RUN_MODE=development").into(),
        );
    }
    let config = &get_config().kms;
    let kms = config
        .open("development")?
        .ok_or(SeedError::Setup("KMS_BACKEND is required"))?;
    let tenant_ref = config
        .tenant_key_wrap_ref
        .as_deref()
        .ok_or(SeedError::Setup("KMS_TENANT_KEY_WRAP_REF is required"))?;
    let host_ref = config
        .host_key_wrap_ref
        .as_deref()
        .ok_or(SeedError::Setup("KMS_HOST_KEY_WRAP_REF is required"))?;
    let url =
        std::env::var("DATABASE_URL").map_err(|_| SeedError::Setup("DATABASE_URL is required"))?;
    let (
        lock,
        WebIdentity {
            tenant,
            host,
            users,
            key,
        },
    ) = tokio::task::spawn_blocking(move || provision(&url)).await??;
    let pool = tokio::task::spawn_blocking(establish_connection_pool)
        .await?
        .map_err(|_| SeedError::Setup("could not open Web IM fixture database pool"))?;
    TenantKeyService::new(pool.clone(), kms.clone(), tenant_ref)
        .get_or_init(tenant.id)
        .await?;
    let host_public_ref = host.host_ref.clone();
    let (lock, app_id) = tokio::task::spawn_blocking(move || {
        let mut lock = lock;
        let app_id = enable_host_im(&mut lock, &host_public_ref, "production")?;
        Ok::<_, SeedError>((lock, app_id))
    })
    .await??;
    let (host_key, signing) = if let Some(key) = key {
        (key.host_key, None)
    } else {
        let issued = HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, host_ref)
            .create_key(tenant.id, host.id, HostKeyEnvironment::Production)
            .await?;
        let signing =
            mp_kernel::host_key::derive_sign_key(&issued.key.host_key, issued.secret.expose());
        (issued.key.host_key, Some(hex::encode(signing.as_slice())))
    };
    let receipt = WebReceipt {
        tenant_ref: PublicIdKind::Tenant.encode(tenant.id.as_u128()),
        host_ref: host.host_ref,
        host_key,
        host_signing_key_hex: signing,
        auth_issuer: "https://127.0.0.1",
        app_id,
        users,
    };
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &receipt)?;
    writeln!(stdout)?;
    stdout.flush()?;
    drop(lock);
    Ok(())
}

/// Holds one operator session lock through identity enrollment and first credential issuance.
fn provision(url: &str) -> Result<(PgConnection, WebIdentity), SeedError> {
    let mut conn = PgConnection::establish(url)
        .map_err(|_| SeedError::Setup("could not connect to Web IM database"))?;
    sql_query("SELECT pg_advisory_lock(hashtextextended('mp-server seed standalone-web-im', 0))")
        .execute(&mut conn)?;
    let identity = conn.transaction::<_, SeedError, _>(|conn| {
        let id = Uuid::now_v7();
        sql_query("INSERT INTO public.tenants(id,name,domain,tenant_ref,config) VALUES ($1,'Standalone Web IM',$2,$3,jsonb_build_object('mp_seed_profile',$4::text)) ON CONFLICT (domain) DO NOTHING")
            .bind::<SqlUuid,_>(id).bind::<Text,_>(DOMAIN)
            .bind::<Text,_>(PublicIdKind::Tenant.encode(id.as_u128())).bind::<Text,_>(PROFILE).execute(conn)?;
        let tenant: SeedTenant = sql_query("SELECT id, state='active' AND coalesce(config->>'mp_seed_profile'=$2,false) AS usable FROM public.tenants WHERE domain=$1")
            .bind::<Text,_>(DOMAIN).bind::<Text,_>(PROFILE).get_result(conn)?;
        if !tenant.usable { return Err(SeedError::FixtureConflict); }
        TenantTx::run_with(conn, tenant.id, |conn| {
            let host = ensure_native_host(conn, tenant.id)?;
            sql_query("INSERT INTO mp_saas.tenant_domain(tenant_id,kind,domain,state,verify_token,verified_at) VALUES ($1,'auth_issuer','127.0.0.1','active','local-fixture-only',now()) ON CONFLICT (domain) DO NOTHING")
                .bind::<SqlUuid,_>(tenant.id).execute(conn)?;
            let issuer: NativeAccount = sql_query("SELECT domain AS user_ref, tenant_id=$1 AND kind='auth_issuer' AND state='active' AS usable FROM mp_saas.tenant_domain WHERE domain='127.0.0.1'")
                .bind::<SqlUuid,_>(tenant.id).get_result(conn)?;
            if !issuer.usable { return Err(SeedError::FixtureConflict); }
            let mut users = Vec::new();
            for name in ["alice", "bob", "carol"] { users.push(ensure_user(conn, tenant.id, name)?); }
            let key: Option<ExistingKey> = sql_query("SELECT host_key, state='active' AND (expires_at IS NULL OR expires_at>now()) AS active FROM mp_identity.host_app_key WHERE host_app_id=$1 AND environment='production' ORDER BY active DESC,created_at DESC LIMIT 1")
                .bind::<SqlUuid,_>(host.id).get_result(conn).optional()?;
            if key.as_ref().is_some_and(|key| !key.active) { return Err(SeedError::FixtureConflict); }
            Ok(WebIdentity { tenant, host, users, key })
        })
    })?;
    Ok((conn, identity))
}

/// Refuses a fixture name collision instead of changing another host's account source.
fn ensure_native_host(conn: &mut PgConnection, tenant: Uuid) -> Result<SeedHost, SeedError> {
    if let Some(host) = sql_query("SELECT id,host_ref,state='active' AND user_source='native' AS usable FROM mp_identity.host_app WHERE tenant_id=$1 AND name=$2")
        .bind::<SqlUuid,_>(tenant).bind::<Text,_>(HOST_NAME).get_result::<SeedHost>(conn).optional()? {
        return if host.usable { Ok(host) } else { Err(SeedError::FixtureConflict) };
    }
    let id = Uuid::now_v7();
    let host = DieselHostAppRepository.create_host_with_id(
        conn,
        tenant,
        id,
        &NewHostApp {
            host_ref: PublicIdKind::Host.encode(id.as_u128()),
            name: HOST_NAME.into(),
            platforms: vec!["web".into()],
            bundle_ids: serde_json::json!({}),
            user_source: "native".into(),
        },
    )?;
    Ok(SeedHost {
        id: host.id,
        host_ref: host.host_ref,
        usable: true,
    })
}

/// Creates a random local password once; reruns preserve the original hash and identity.
fn ensure_user(conn: &mut PgConnection, tenant: Uuid, name: &str) -> Result<WebUser, SeedError> {
    let login_id = format!("{name}@web-im.example.test");
    let mut entropy = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut entropy);
    let password = zeroize::Zeroizing::new(URL_SAFE_NO_PAD.encode(entropy));
    let mut salt_bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut salt_bytes);
    let salt = SaltString::encode_b64(&salt_bytes)
        .map_err(|_| SeedError::Setup("password salt encoding failed"))?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|_| SeedError::Setup("password hashing failed"))?
        .to_string();
    let id = Uuid::now_v7();
    let inserted = sql_query("INSERT INTO mp_auth.mp_user(id,tenant_id,user_ref,source,login_id,login_id_kind,password_hash,nickname) VALUES ($1,$2,$3,'native',$4,'email',$5,$6) ON CONFLICT (tenant_id,login_id_kind,login_id) DO NOTHING")
        .bind::<SqlUuid,_>(id).bind::<SqlUuid,_>(tenant).bind::<Text,_>(PublicIdKind::EndUser.encode(id.as_u128()))
        .bind::<Text,_>(&login_id).bind::<Text,_>(RedactedBind(hash.as_str())).bind::<Text,_>(name).execute(conn)?;
    let account: NativeAccount = sql_query("SELECT user_ref, source='native' AND state='active' AND password_hash IS NOT NULL AS usable FROM mp_auth.mp_user WHERE tenant_id=$1 AND login_id_kind='email' AND login_id=$2")
        .bind::<SqlUuid,_>(tenant).bind::<Text,_>(&login_id).get_result(conn)?;
    if !account.usable {
        return Err(SeedError::FixtureConflict);
    }
    Ok(WebUser {
        login_id,
        user_ref: account.user_ref,
        password: (inserted == 1).then(|| password.to_string()),
    })
}
