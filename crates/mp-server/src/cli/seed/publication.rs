//! Publishes the validated Dimina sample to its tenant's stable slot.

use std::{
    collections::HashSet,
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use diesel::{
    sql_query,
    sql_types::{BigInt, Binary, Bool, Integer, Jsonb, Text, Uuid as SqlUuid},
    OptionalExtension, PgConnection, QueryableByName, RunQueryDsl,
};
use mp_kernel::ids::PublicIdKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::ZipArchive;

use super::{SeedError, DOMAIN};
use crate::{
    config::get_config,
    db::DbPool,
    middleware::TenantContext,
    repository::{diesel_impl::TenantTx, RepositoryError},
    services::snapshot_reader::SnapshotReader,
    storage::{create_storage_backend, package_integrity::matches_package_digest, ObjectKey},
};

const PACKAGE_LIMIT: u64 = 20 * 1024 * 1024;
const MAIN_LIMIT: u64 = 4 * 1024 * 1024;
const CONFIG_LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SampleConfig {
    app_id: String,
    name: String,
    path: String,
    version_name: String,
}

pub(super) struct Archive {
    info: SampleConfig,
    bytes: Vec<u8>,
    hash: [u8; 32],
    app_config: Value,
    pages: Vec<String>,
    main_size: i64,
    file_count: i32,
}

impl Archive {
    /// Loads the compiled ZIP and validates its identity and entry against the Dimina config.
    pub(super) fn read(path: &Path) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let info: SampleConfig = serde_json::from_slice(&read_limited(
            File::open(path.with_file_name("config.json"))?,
            CONFIG_LIMIT,
        )?)?;
        let alias = info.app_id.as_bytes();
        if !(4..=32).contains(&alias.len())
            || !alias[0].is_ascii_lowercase()
            || !alias
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
            || path.file_stem().and_then(|name| name.to_str()) != Some(info.app_id.as_str())
            || info.name.trim().is_empty()
            || info.version_name.trim().is_empty()
        {
            return Err(SeedError::Setup(
                "sample ZIP and config.json must identify the same app and version",
            )
            .into());
        }
        let bytes = read_limited(File::open(path)?, PACKAGE_LIMIT)?;
        let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
        let (main_size, file_count) = validate_entries(&mut zip)?;
        let mut app_config: Value = serde_json::from_slice(&read_limited(
            zip.by_name("main/app-config.json")?,
            CONFIG_LIMIT,
        )?)?;
        let pages: Vec<String> = serde_json::from_value(app_config["app"]["pages"].clone())?;
        if !pages.contains(&info.path) {
            return Err(SeedError::Setup(
                "sample config entry is absent from the compiled app pages",
            )
            .into());
        }
        app_config["app"]["entryPagePath"] = Value::String(info.path.clone());
        drop(zip);
        Ok(Self {
            info,
            hash: Sha256::digest(&bytes).into(),
            bytes,
            app_config,
            pages,
            main_size: i64::try_from(main_size)?,
            file_count,
        })
    }
}

/// Reads at most the package or metadata quota, even if the source changes while being read.
fn read_limited(
    source: impl Read,
    limit: u64,
) -> Result<Vec<u8>, Box<dyn std::error::Error + Send + Sync>> {
    let mut bytes = Vec::new();
    source.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(SeedError::Setup("sample package or config exceeds its size limit").into());
    }
    Ok(bytes)
}

/// Rejects unsafe paths, symlinks and inflated sizes, and verifies ZIP file data before upload.
fn validate_entries(
    zip: &mut ZipArchive<Cursor<&Vec<u8>>>,
) -> Result<(u64, i32), Box<dyn std::error::Error + Send + Sync>> {
    let mut names = HashSet::new();
    let mut main_size = 0;
    let mut total_size = 0;
    let mut file_count = 0;
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        if file.enclosed_name().is_none()
            || file.is_symlink()
            || !names.insert(file.name().to_owned())
        {
            return Err(
                SeedError::Setup("sample ZIP contains an unsafe or duplicate entry").into(),
            );
        }
        if file.is_dir() {
            continue;
        }
        let size = file.size();
        if file.name().starts_with("main/") {
            main_size += size.min(PACKAGE_LIMIT + 1);
        }
        total_size += size.min(PACKAGE_LIMIT + 1);
        if main_size > MAIN_LIMIT || total_size > PACKAGE_LIMIT {
            return Err(SeedError::Setup("expanded sample package exceeds its size limit").into());
        }
        if std::io::copy(&mut file.take(size + 1), &mut std::io::sink())? != size {
            return Err(SeedError::Setup("sample ZIP entry length differs from its header").into());
        }
        file_count += 1;
    }
    if !names.contains("main/logic.js") {
        return Err(SeedError::Setup("sample ZIP does not contain main/logic.js").into());
    }
    Ok((main_size, file_count))
}

#[derive(Serialize)]
pub(super) struct ReleaseReceipt {
    app_id: String,
    app_alias: String,
    version_name: String,
    version_code: i64,
    sha256: String,
}

struct Publication {
    tenant: Uuid,
    host: Uuid,
    org_ref: String,
    app: Uuid,
    version: Uuid,
    artifact: Uuid,
    key: ObjectKey,
    app_ref: String,
    archive: Archive,
}

#[derive(QueryableByName)]
struct ExistingRelease {
    #[diesel(sql_type = BigInt)]
    version_code: i64,
}

#[derive(QueryableByName)]
struct Occupied {
    #[diesel(sql_type = Bool)]
    present: bool,
}

#[derive(QueryableByName)]
struct Organization {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = BigInt)]
    owner_user_id: i64,
}

/// Uploads the original object first, then atomically publishes its metadata and stable slot.
pub(super) async fn publish(
    archive: Archive,
    pool: DbPool,
    tenant: Uuid,
    host: Uuid,
    org_ref: String,
) -> Result<ReleaseReceipt, Box<dyn std::error::Error>> {
    let app = Uuid::new_v5(
        &tenant,
        format!("seed/sample-app/{}", archive.info.app_id).as_bytes(),
    );
    let version = Uuid::new_v5(&app, archive.info.version_name.as_bytes());
    let publication = std::sync::Arc::new(Publication {
        tenant,
        host,
        org_ref,
        app,
        version,
        artifact: Uuid::new_v5(&version, b"zip"),
        key: ObjectKey::package(tenant, app, version),
        app_ref: PublicIdKind::MiniApp.encode(app.as_u128()),
        archive,
    });
    let config = get_config();
    let bucket = &config.dist.package_bucket;
    if config.filesystem.get_bucket(bucket).is_none() {
        return Err(SeedError::Setup(
            "PACKAGE_BUCKET must be configured on the seed storage backend",
        )
        .into());
    }
    let snapshots = snapshot_reader(pool.clone())?;
    let preflight = publication.clone();
    let reading = pool.clone();
    let existing = tokio::task::spawn_blocking(move || {
        let mut conn = reading.get()?;
        TenantTx::run(&mut conn, tenant, |conn| preflight.existing(conn))
    })
    .await??;
    let storage = create_storage_backend(&config.filesystem);
    if existing.is_some() && storage.exists(bucket, publication.key.as_str()).await? {
        let stored = storage
            .download_stream(bucket, publication.key.as_str())
            .await?;
        if !matches_package_digest(
            stored,
            publication.archive.bytes.len() as u64,
            &publication.archive.hash,
        )
        .await?
        {
            return Err(
                SeedError::Setup("stored sample ZIP differs from the published digest").into(),
            );
        }
    } else {
        storage
            .upload(
                bucket,
                publication.key.as_str(),
                publication.archive.bytes.clone(),
                Some("application/zip"),
            )
            .await?;
    }
    let committed = publication.clone();
    let version_code = tokio::task::spawn_blocking(move || {
        let mut conn = pool.get()?;
        TenantTx::run(&mut conn, tenant, |conn| committed.commit(conn))
    })
    .await??;
    snapshots
        .invalidate(
            &TenantContext {
                tenant_id: tenant,
                tenant_domain: DOMAIN.into(),
                tenant_status: "active".into(),
                is_system_admin: false,
            },
            app,
        )
        .await;
    tracing::debug!(tenant_id = %tenant, miniapp_id = %app, version_code, "published sample application");
    Ok(ReleaseReceipt {
        app_id: publication.app_ref.clone(),
        app_alias: publication.archive.info.app_id.clone(),
        version_name: publication.archive.info.version_name.clone(),
        version_code,
        sha256: hex::encode(publication.archive.hash),
    })
}

/// Uses the configured shared cache and existing invalidation channel when Redis is enabled.
fn snapshot_reader(pool: DbPool) -> Result<SnapshotReader, Box<dyn std::error::Error>> {
    let reader = SnapshotReader::new(pool);
    #[cfg(feature = "redis-cache")]
    if get_config()
        .adapters
        .cache
        .backend
        .eq_ignore_ascii_case("redis")
    {
        let topology = mp_infra::redis_runtime::RedisConfig::from_platform_env()?;
        let keys = crate::config::redis_cache_keyspace()?;
        let cache = mp_infra::cache::CacheClient::from_topology(topology, keys)?;
        return Ok(reader.with_redis(cache, std::sync::Arc::default()));
    }
    Ok(reader)
}

impl Publication {
    /// Accepts an identical active publication and rejects aliases already occupied by other data.
    fn existing(&self, conn: &mut PgConnection) -> Result<Option<i64>, RepositoryError> {
        let release = sql_query(
            "SELECT release.version_code
             FROM mp_miniapp.miniapp app
             JOIN mp_developer.developer_org org ON org.id = app.org_id AND org.tenant_id = app.tenant_id
             JOIN mp_miniapp.miniapp_version version ON version.miniapp_id = app.id AND version.tenant_id = app.tenant_id
             JOIN mp_miniapp.package_artifact artifact ON artifact.id = version.package_id AND artifact.miniapp_id = app.id
                 AND artifact.tenant_id = app.tenant_id
             JOIN mp_release.release release ON release.version_id = version.id AND release.miniapp_id = app.id
                 AND release.tenant_id = app.tenant_id
             JOIN mp_release.miniapp_host_binding binding ON binding.miniapp_id = app.id AND binding.tenant_id = app.tenant_id
             WHERE app.tenant_id = $1 AND app.id = $2 AND app.app_id = $3 AND app.app_alias = $4 AND org.org_ref = $5
               AND app.state = 'active' AND app.listing = 'listed'
               AND version.id = $6 AND version.version_name = $7 AND version.state = 'online'
               AND artifact.id = $8 AND artifact.storage_key = $9 AND artifact.sha256 = $10
               AND release.state = 'active' AND release.slot = 'stable' AND release.ratio = 100
               AND binding.host_app_id = $11 AND binding.state = 'approved'
               AND app.name = $12 AND artifact.app_config = $13 AND artifact.size_bytes = $14",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<Text, _>(&self.app_ref)
        .bind::<Text, _>(&self.archive.info.app_id)
        .bind::<Text, _>(&self.org_ref)
        .bind::<SqlUuid, _>(self.version)
        .bind::<Text, _>(&self.archive.info.version_name)
        .bind::<SqlUuid, _>(self.artifact)
        .bind::<Text, _>(self.key.as_str())
        .bind::<Binary, _>(self.archive.hash.as_slice())
        .bind::<SqlUuid, _>(self.host)
        .bind::<Text, _>(&self.archive.info.name)
        .bind::<Jsonb, _>(&self.archive.app_config)
        .bind::<BigInt, _>(self.archive.bytes.len() as i64)
        .get_result::<ExistingRelease>(conn).optional()?;
        if let Some(release) = release {
            return Ok(Some(release.version_code));
        }
        let occupied = sql_query(
            "SELECT EXISTS (SELECT 1 FROM mp_miniapp.miniapp
                WHERE tenant_id = $1 AND (id = $2 OR app_alias = $3)) AS present",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<Text, _>(&self.archive.info.app_id)
        .get_result::<Occupied>(conn)?;
        if occupied.present {
            return Err(RepositoryError::Validation(
                "sample app alias already has a different publication".into(),
            ));
        }
        Ok(None)
    }

    /// Installs the validated version and promotes it to the active stable release in one transaction.
    fn commit(&self, conn: &mut PgConnection) -> Result<i64, RepositoryError> {
        if let Some(version_code) = self.existing(conn)? {
            return Ok(version_code);
        }
        let org = sql_query("SELECT id, owner_user_id FROM mp_developer.developer_org WHERE tenant_id = $1 AND org_ref = $2")
            .bind::<SqlUuid, _>(self.tenant)
            .bind::<Text, _>(&self.org_ref)
            .get_result::<Organization>(conn)?;
        sql_query(
            "INSERT INTO mp_miniapp.miniapp(id,tenant_id,org_id,app_id,app_alias,name,state,listing)
             VALUES ($1,$2,$3,$4,$5,$6,'active','listed')"
        ).bind::<SqlUuid, _>(self.app)
            .bind::<SqlUuid, _>(self.tenant)
            .bind::<SqlUuid, _>(org.id)
            .bind::<Text, _>(&self.app_ref)
            .bind::<Text, _>(&self.archive.info.app_id)
            .bind::<Text, _>(&self.archive.info.name)
            .execute(conn)?;
        sql_query(
            "INSERT INTO mp_miniapp.package_artifact(id,tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)"
        ).bind::<SqlUuid, _>(self.artifact)
            .bind::<SqlUuid, _>(self.tenant)
            .bind::<SqlUuid, _>(self.app)
            .bind::<Text, _>(self.key.as_str())
            .bind::<Binary, _>(self.archive.hash.as_slice())
            .bind::<BigInt, _>(self.archive.bytes.len() as i64)
            .bind::<BigInt, _>(self.archive.main_size)
            .bind::<Integer, _>(self.archive.file_count)
            .bind::<Jsonb, _>(&self.archive.app_config)
            .bind::<diesel::sql_types::Array<Text>, _>(&self.archive.pages)
            .bind::<BigInt, _>(org.owner_user_id)
            .execute(conn)?;
        sql_query(
            "INSERT INTO mp_miniapp.miniapp_version(id,tenant_id,miniapp_id,version_name,package_id,state,submitted_by)
             VALUES ($1,$2,$3,$4,$5,'dev',$6)"
        ).bind::<SqlUuid, _>(self.version)
            .bind::<SqlUuid, _>(self.tenant)
            .bind::<SqlUuid, _>(self.app)
            .bind::<Text, _>(&self.archive.info.version_name)
            .bind::<SqlUuid, _>(self.artifact)
            .bind::<BigInt, _>(org.owner_user_id)
            .execute(conn)?;
        sql_query(
            "INSERT INTO mp_release.miniapp_host_binding(tenant_id,miniapp_id,host_app_id,state,decided_by,decided_at)
             VALUES ($1,$2,$3,'approved',$4,now())"
        ).bind::<SqlUuid, _>(self.tenant)
            .bind::<SqlUuid, _>(self.app)
            .bind::<SqlUuid, _>(self.host)
            .bind::<BigInt, _>(org.owner_user_id)
            .execute(conn)?;
        let release = sql_query(
            "INSERT INTO mp_release.release(tenant_id,miniapp_id,version_id,slot,ratio,created_by)
             VALUES ($1,$2,$3,'stable',100,$4) RETURNING version_code",
        )
        .bind::<SqlUuid, _>(self.tenant)
        .bind::<SqlUuid, _>(self.app)
        .bind::<SqlUuid, _>(self.version)
        .bind::<BigInt, _>(org.owner_user_id)
        .get_result::<ExistingRelease>(conn)?;
        sql_query("UPDATE mp_miniapp.miniapp_version SET state = 'online', approved_at = now() WHERE id = $1 AND tenant_id = $2")
            .bind::<SqlUuid, _>(self.version)
            .bind::<SqlUuid, _>(self.tenant)
            .execute(conn)?;
        Ok(release.version_code)
    }
}
