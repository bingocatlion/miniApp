//! Operator-only bootstrap for the Dimina sample app and its demonstration identities.

use std::{io::Write, sync::Arc};

use diesel::{
    result::Error as SqlError,
    sql_query,
    sql_types::{BigInt, Bool, Text, Uuid as SqlUuid},
    Connection, OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use serde::Serialize;
use uuid::Uuid;

#[cfg(feature = "miniapp-distribution")]
mod publication;

mod console;
#[cfg(feature = "im")]
mod web_im;

use super::SeedCommands;
use crate::{
    config::get_config,
    db::establish_connection_pool,
    repository::{
        diesel_impl::{host_app::DieselHostAppRepository, TenantTx},
        HostAppRepository, NewHostApp, RepositoryError,
    },
    services::{
        host_app::{HostAppService, HostKeyEnvironment},
        tenant_key::TenantKeyService,
    },
};

#[cfg(feature = "im")]
use crate::repository::diesel_impl::{
    device_key::DeviceScope, enable_host_im, host_session::HostSessionRepository,
};

const DOMAIN: &str = "sample-app.demo.invalid";
const HOST_NAME: &str = "Dimina sample host";

#[derive(Debug, thiserror::Error)]
enum SeedError {
    #[error("seed sample-app requires RUN_MODE=development or staging")]
    RunMode,
    #[error("{0}")]
    Setup(&'static str),
    #[error("sample fixture conflicts with existing tenant, host, or key state")]
    FixtureConflict,
    #[error("sample fixture database operation failed: {0}")]
    Database(#[from] SqlError),
    #[error("sample fixture repository operation failed: {0}")]
    Repository(#[from] RepositoryError),
}

#[derive(QueryableByName)]
struct SeedTenant {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Bool)]
    usable: bool,
}

#[derive(QueryableByName)]
struct SeedHost {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Text)]
    host_ref: String,
    #[diesel(sql_type = Bool)]
    usable: bool,
}

#[derive(QueryableByName)]
struct SeedOrg {
    #[diesel(sql_type = Text)]
    org_ref: String,
}

#[derive(QueryableByName)]
struct ExistingKey {
    #[diesel(sql_type = Text)]
    host_key: String,
    #[diesel(sql_type = Bool)]
    active: bool,
}

struct Identity {
    tenant: SeedTenant,
    host: SeedHost,
    org: SeedOrg,
    key: Option<ExistingKey>,
}

#[derive(Serialize)]
struct Receipt<'a> {
    tenant_ref: String,
    tenant_domain: &'static str,
    host_ref: &'a str,
    host_key: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_key_secret: Option<&'a str>,
    developer_org_ref: &'a str,
    #[cfg(feature = "miniapp-distribution")]
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<publication::ReleaseReceipt>,
    #[cfg(feature = "im")]
    #[serde(skip_serializing_if = "Option::is_none")]
    im: Option<ImReceipt>,
}

#[cfg(feature = "im")]
#[derive(Serialize)]
struct ImReceipt {
    app_id: i64,
    users: Vec<DemoUser>,
}

#[cfg(feature = "im")]
#[derive(Serialize)]
struct DemoUser {
    host_user_id: &'static str,
    user_ref: String,
}

/// Validate the runtime before opening the KMS or any database connection.
pub(super) async fn execute(
    command: &SeedCommands,
    cli_mode: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature = "im")]
    if matches!(command, SeedCommands::StandaloneWebIm) {
        return web_im::execute(cli_mode).await;
    }
    if matches!(command, SeedCommands::ConsoleDemo) {
        return console::execute(cli_mode).await;
    }
    #[allow(irrefutable_let_patterns)]
    let SeedCommands::SampleApp {
        #[cfg(feature = "miniapp-distribution")]
        package,
        #[cfg(feature = "im")]
        with_im,
    } = command
    else {
        unreachable!("non-sample seed command was dispatched above")
    };
    let mode = seed_mode(cli_mode, std::env::var_os("RUN_MODE").as_deref())?;
    #[cfg(feature = "miniapp-distribution")]
    let archive = match package {
        Some(path) => {
            let path = path.clone();
            Some(
                tokio::task::spawn_blocking(move || publication::Archive::read(&path))
                    .await?
                    .map_err(|error| -> Box<dyn std::error::Error> { error })?,
            )
        }
        None => None,
    };
    let config = &get_config().kms;
    let kms = config.open(mode)?.ok_or(SeedError::Setup(
        "KMS_BACKEND is required for seed sample-app",
    ))?;
    let tenant_key_ref = config
        .tenant_key_wrap_ref
        .as_deref()
        .filter(|reference| !reference.is_empty())
        .ok_or(SeedError::Setup(
            "KMS_TENANT_KEY_WRAP_REF is required for seed sample-app",
        ))?;
    let host_key_ref = config
        .host_key_wrap_ref
        .as_deref()
        .filter(|reference| !reference.is_empty())
        .ok_or(SeedError::Setup(
            "KMS_HOST_KEY_WRAP_REF is required for seed sample-app",
        ))?;
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| SeedError::Setup("DATABASE_URL is required for seed sample-app"))?;

    let (
        lock,
        Identity {
            tenant,
            host,
            org,
            key,
        },
    ) = tokio::task::spawn_blocking(move || provision_identity(&url)).await??;
    let pool = tokio::task::spawn_blocking(establish_connection_pool)
        .await?
        .map_err(|_| SeedError::Setup("could not open the sample fixture database pool"))?;
    TenantKeyService::new(pool.clone(), kms.clone(), tenant_key_ref)
        .get_or_init(tenant.id)
        .await?;
    #[cfg(feature = "im")]
    let (lock, im) = if *with_im {
        let host_ref = host.host_ref.clone();
        let scope = DeviceScope {
            tenant_id: tenant.id,
            host_app_id: host.id,
        };
        tokio::task::spawn_blocking(move || {
            let mut lock = lock;
            let im = provision_im(&mut lock, scope, &host_ref)?;
            Ok::<_, SeedError>((lock, Some(im)))
        })
        .await??
    } else {
        (lock, None)
    };
    #[cfg(feature = "miniapp-distribution")]
    let release = match archive {
        Some(archive) => Some(
            publication::publish(
                archive,
                pool.clone(),
                tenant.id,
                host.id,
                org.org_ref.clone(),
            )
            .await?,
        ),
        None => None,
    };
    let (host_key, secret) = match key {
        Some(key) => (key.host_key, None),
        None => {
            let issued =
                HostAppService::new(pool, Arc::new(DieselHostAppRepository), kms, host_key_ref)
                    .create_key(tenant.id, host.id, HostKeyEnvironment::Production)
                    .await
                    .map_err(|_| SeedError::Setup("could not issue the sample host key"))?;
            (issued.key.host_key, Some(issued.secret))
        }
    };
    tracing::debug!(tenant_id = %tenant.id, host_app_id = %host.id, created_key = secret.is_some(), "seeded sample identity");
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(
        &mut stdout,
        &Receipt {
            tenant_ref: PublicIdKind::Tenant.encode(tenant.id.as_u128()),
            tenant_domain: DOMAIN,
            host_ref: &host.host_ref,
            host_key: &host_key,
            host_key_secret: secret.as_ref().map(|secret| secret.expose().as_str()),
            developer_org_ref: &org.org_ref,
            #[cfg(feature = "miniapp-distribution")]
            release,
            #[cfg(feature = "im")]
            im,
        },
    )?;
    writeln!(stdout)?;
    stdout.flush()?;
    drop(lock);
    Ok(())
}

/// Enroll the same host as the IM operator command and provision its two ordinary users.
#[cfg(feature = "im")]
fn provision_im(
    conn: &mut PgConnection,
    scope: DeviceScope,
    host_ref: &str,
) -> Result<ImReceipt, SeedError> {
    const HOST_USERS: [&str; 2] = ["sample-alice", "sample-bob"];
    let app_id = enable_host_im(conn, host_ref, "production")?;
    let user_ids = HostSessionRepository::ensure_users(conn, scope, &HOST_USERS)
        .map_err(|_| SeedError::Setup("could not provision the IM demo accounts"))?;
    let users = HOST_USERS
        .into_iter()
        .zip(user_ids)
        .map(|(host_user_id, id)| DemoUser {
            host_user_id,
            user_ref: PublicIdKind::EndUser.encode(id.as_u128()),
        })
        .collect();
    tracing::debug!(%host_ref, app_id, "seeded IM demo host");
    Ok(ImReceipt { app_id, users })
}

/// An explicit CLI mode cannot override a more restrictive deployment environment.
fn seed_mode(
    cli_mode: &str,
    env_mode: Option<&std::ffi::OsStr>,
) -> Result<&'static str, SeedError> {
    let env_mode = env_mode.and_then(std::ffi::OsStr::to_str);
    match (cli_mode, env_mode) {
        ("staging", Some("development" | "staging")) | ("development", Some("staging")) => {
            Ok("staging")
        }
        ("development", Some("development")) => Ok("development"),
        _ => Err(SeedError::RunMode),
    }
}

/// Hold a dedicated session lock through key issuance so concurrent operators share one receipt.
fn provision_identity(url: &str) -> Result<(PgConnection, Identity), SeedError> {
    let mut conn = PgConnection::establish(url)
        .map_err(|_| SeedError::Setup("could not connect to the sample fixture database"))?;
    sql_query("SELECT pg_advisory_lock(hashtextextended('mp-server seed sample-app', 0))")
        .execute(&mut conn)?;
    let identity = conn.transaction::<_, SeedError, _>(|conn| {
        let id = Uuid::now_v7();
        sql_query(
            "INSERT INTO public.tenants (id, name, domain, tenant_ref, config)
             VALUES ($1, 'Dimina sample tenant', $2, $3, '{\"mp_seed_profile\":\"sample-app-v1\"}')
             ON CONFLICT (domain) DO NOTHING",
        )
        .bind::<SqlUuid, _>(id)
        .bind::<Text, _>(DOMAIN)
        .bind::<Text, _>(PublicIdKind::Tenant.encode(id.as_u128()))
        .execute(conn)?;
        let tenant: SeedTenant = sql_query(
            "SELECT id, coalesce(config->>'mp_seed_profile' = 'sample-app-v1', false)
                        AND state = 'active' AS usable
             FROM public.tenants WHERE domain = $1",
        )
        .bind::<Text, _>(DOMAIN)
        .get_result(conn)?;
        if !tenant.usable {
            return Err(SeedError::FixtureConflict);
        }
        TenantTx::run_with(conn, tenant.id, |conn| {
            let host = ensure_host(conn, tenant.id)?;
            let org = ensure_org(conn, tenant.id)?;
            let key: Option<ExistingKey> = sql_query(
                "SELECT host_key, state = 'active' AND
                                  (expires_at IS NULL OR expires_at > now()) AS active
                 FROM mp_identity.host_app_key
                 WHERE host_app_id = $1 AND environment = 'production'
                 ORDER BY active DESC, created_at DESC LIMIT 1",
            )
            .bind::<SqlUuid, _>(host.id)
            .get_result(conn)
            .optional()?;
            if key.as_ref().is_some_and(|key| !key.active) {
                return Err(SeedError::FixtureConflict);
            }
            Ok(Identity {
                tenant,
                host,
                org,
                key,
            })
        })
    })?;
    Ok((conn, identity))
}

/// Reuse the tenant's named demo host or create one with a canonical public reference.
fn ensure_host(conn: &mut PgConnection, tenant_id: Uuid) -> Result<SeedHost, SeedError> {
    let existing: Option<SeedHost> = sql_query(
        "SELECT id, host_ref, state = 'active' AND user_source = 'host' AS usable
         FROM mp_identity.host_app WHERE tenant_id = $1 AND name = $2",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(HOST_NAME)
    .get_result(conn)
    .optional()?;
    if let Some(host) = existing {
        return if host.usable {
            Ok(host)
        } else {
            Err(SeedError::FixtureConflict)
        };
    }
    let id = Uuid::now_v7();
    let host = DieselHostAppRepository.create_host_with_id(
        conn,
        tenant_id,
        id,
        &NewHostApp {
            host_ref: PublicIdKind::Host.encode(id.as_u128()),
            name: HOST_NAME.to_owned(),
            platforms: ["android", "ios", "harmony", "web"]
                .map(str::to_owned)
                .into(),
            bundle_ids: serde_json::json!({}),
            user_source: "host".to_owned(),
        },
    )?;
    Ok(SeedHost {
        id: host.id,
        host_ref: host.host_ref,
        usable: true,
    })
}

/// Create an approved seed organization and a disabled account to own its demo assets.
fn ensure_org(conn: &mut PgConnection, tenant_id: Uuid) -> Result<SeedOrg, SqlError> {
    let existing = sql_query(
        "SELECT org_ref FROM mp_developer.developer_org
         WHERE tenant_id = $1 AND name = 'Dimina sample developer'",
    )
    .bind::<SqlUuid, _>(tenant_id)
    .get_result(conn)
    .optional()?;
    if let Some(org) = existing {
        return Ok(org);
    }
    let owner = 1 + (rand::random::<i64>() & ((1_i64 << 62) - 1));
    sql_query(
        "INSERT INTO public.users (id, tenant_id, username, email, password_hash, is_active)
         VALUES ($1, $2, 'sample-app-owner', 'sample-app-owner@demo.invalid', '!', false)",
    )
    .bind::<BigInt, _>(owner)
    .bind::<SqlUuid, _>(tenant_id)
    .execute(conn)?;

    let id = Uuid::now_v7();
    let org_ref = PublicIdKind::DeveloperOrg.encode(id.as_u128());
    sql_query(
        "INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
         VALUES ($1, $2, $3, 'Dimina sample developer', $4, 'active')",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<SqlUuid, _>(tenant_id)
    .bind::<Text, _>(&org_ref)
    .bind::<BigInt, _>(owner)
    .execute(conn)?;
    sql_query(
        "INSERT INTO mp_developer.developer_member (org_id, user_id, role)
         VALUES ($1, $2, 'owner')",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<BigInt, _>(owner)
    .execute(conn)?;
    Ok(SeedOrg { org_ref })
}
