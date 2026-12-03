//! Seeds the three local consoles through the same database tables used at sign-in.

use std::collections::HashMap;

use diesel::{
    prelude::*,
    sql_query,
    sql_types::{BigInt, Bool, Integer, Nullable, Text, Uuid as SqlUuid},
};
use mp_kernel::ids::PublicIdKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{cli::commands::hash_password_internal, repository::diesel_impl::TenantTx};

const DOMAIN: &str = "console-demo.demo.invalid";
const ORG_NAME: &str = "Console demo developer";

struct Account {
    username: &'static str,
    kind: &'static str,
    role: &'static str,
    public_id: Uuid,
}

const DEVELOPER: Account = Account {
    username: "console-demo-dev",
    kind: "developer",
    role: "developer_account",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c101),
};
const STAFF: Account = Account {
    username: "console-demo-tenant",
    kind: "tenant_staff",
    role: "tenant_reviewer",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c102),
};
const OPERATOR: Account = Account {
    username: "console-demo-ops",
    kind: "operator",
    role: "platform_admin",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c103),
};
const DEVELOPER_VIEWER: Account = Account {
    username: "console-demo-dev-viewer",
    kind: "developer",
    role: "developer_account",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c104),
};
const TENANT_OWNER: Account = Account {
    username: "console-demo-tenant-owner",
    kind: "tenant_staff",
    role: "tenant_owner",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c105),
};
const TENANT_AUDITOR: Account = Account {
    username: "console-demo-tenant-auditor",
    kind: "tenant_staff",
    role: "tenant_auditor",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c106),
};
const OPERATIONS_AUDITOR: Account = Account {
    username: "console-demo-ops-auditor",
    kind: "operator",
    role: "platform_auditor",
    public_id: Uuid::from_u128(0x019b12a90e007700a0f080e67d93c107),
};

const MENU_SEEDS: [&str; 3] = [
    include_str!("../../api/menu/developer_menu_seeds.json"),
    include_str!("../../api/menu/tenant_menu_seeds.json"),
    include_str!("../../api/menu/operations_menu_seeds.json"),
];

#[derive(Debug, thiserror::Error)]
enum SeedError {
    #[error("seed console-demo requires RUN_MODE=development and CLI development mode")]
    RunMode,
    #[error("{0}")]
    Setup(&'static str),
    #[error("an existing console demo fixture conflicts: {0}")]
    Conflict(String),
    #[error("console demo database operation failed: {0}")]
    Database(#[from] diesel::result::Error),
}

#[derive(Deserialize)]
struct MenuSeed {
    surface: String,
    routes: Vec<MenuEntry>,
}

#[derive(Deserialize)]
struct MenuEntry {
    key: String,
    path: String,
    parent: Option<String>,
    icon: String,
    order: i32,
    constant: bool,
    hide_in_menu: bool,
    permission_code: Option<String>,
    component: String,
    redirect: Option<String>,
}

#[derive(QueryableByName)]
struct ExistingAccount {
    #[diesel(sql_type = BigInt)]
    id: i64,
    #[diesel(sql_type = Bool)]
    matches_fixture: bool,
}

#[derive(QueryableByName)]
struct ExistingMenu {
    #[diesel(sql_type = Integer)]
    id: i32,
    #[diesel(sql_type = Bool)]
    matches_fixture: bool,
}

#[derive(QueryableByName)]
struct ExistingFixture {
    #[diesel(sql_type = SqlUuid)]
    id: Uuid,
    #[diesel(sql_type = Bool)]
    matches_fixture: bool,
}

#[derive(Serialize)]
struct Receipt {
    tenant_ref: String,
    tenant_domain: &'static str,
    developer_login: String,
    tenant_login: &'static str,
    operations_login: &'static str,
    developer_viewer_login: String,
    tenant_owner_login: &'static str,
    tenant_auditor_login: &'static str,
    operations_auditor_login: &'static str,
    installed_menu_rows: usize,
}

/// Checks development mode before opening a database connection.
pub(super) async fn execute(cli_mode: &str) -> Result<(), Box<dyn std::error::Error>> {
    if cli_mode != "development" || std::env::var("RUN_MODE").as_deref() != Ok("development") {
        return Err(SeedError::RunMode.into());
    }
    let url = std::env::var("DATABASE_URL")
        .map_err(|_| SeedError::Setup("DATABASE_URL is required for seed console-demo"))?;
    let receipt = tokio::task::spawn_blocking(move || provision(&url)).await??;
    serde_json::to_writer(std::io::stdout().lock(), &receipt)?;
    println!();
    Ok(())
}

/// Installs or verifies the entire demo in one transaction serialized against another seed run.
fn provision(url: &str) -> Result<Receipt, SeedError> {
    let seeds = MENU_SEEDS
        .into_iter()
        .map(serde_json::from_str::<MenuSeed>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| SeedError::Setup("invalid embedded console menu seeds"))?;
    let mut conn = PgConnection::establish(url)
        .map_err(|_| SeedError::Setup("could not connect to the console fixture database"))?;
    conn.transaction::<_, SeedError, _>(|conn| {
        sql_query(
            "SELECT pg_advisory_xact_lock(hashtextextended('mp-server seed console-demo', 0))",
        )
        .execute(conn)?;
        let tenant = ensure_tenants(conn)?;
        TenantTx::run_with(conn, tenant, |conn| {
            ensure_console_domain(conn, tenant)?;
            let developer = ensure_account(conn, tenant, &DEVELOPER)?;
            let viewer = ensure_account(conn, tenant, &DEVELOPER_VIEWER)?;
            ensure_account(conn, tenant, &STAFF)?;
            ensure_account(conn, tenant, &TENANT_OWNER)?;
            ensure_account(conn, tenant, &TENANT_AUDITOR)?;
            let organization = ensure_organization(conn, tenant, developer)?;
            ensure_membership(conn, organization, viewer, "viewer")
        })?;
        TenantTx::run_with(conn, Uuid::nil(), |conn| {
            ensure_account(conn, Uuid::nil(), &OPERATOR)?;
            ensure_account(conn, Uuid::nil(), &OPERATIONS_AUDITOR)
        })?;

        let mut installed_menu_rows = 0;
        for seed in &seeds {
            let owner = (seed.surface != "admin").then_some(tenant);
            installed_menu_rows += TenantTx::run_with(conn, owner.unwrap_or_default(), |conn| {
                ensure_menus(conn, owner, seed)
            })?;
        }
        tracing::debug!(%tenant, installed_menu_rows, "verified local console seed");
        Ok(Receipt {
            tenant_ref: PublicIdKind::Tenant.encode(tenant.as_u128()),
            tenant_domain: DOMAIN,
            developer_login: fixture_email(&DEVELOPER),
            tenant_login: STAFF.username,
            operations_login: OPERATOR.username,
            developer_viewer_login: fixture_email(&DEVELOPER_VIEWER),
            tenant_owner_login: TENANT_OWNER.username,
            tenant_auditor_login: TENANT_AUDITOR.username,
            operations_auditor_login: OPERATIONS_AUDITOR.username,
            installed_menu_rows,
        })
    })
}

/// Installs the demo tenant or verifies its marker, and ensures a system tenant exists.
fn ensure_tenants(conn: &mut PgConnection) -> Result<Uuid, SeedError> {
    let id = Uuid::now_v7();
    sql_query(
        "INSERT INTO public.tenants (id, name, domain, tenant_ref, config)
         VALUES ($1, 'Console demo', $2, $3, '{\"mp_seed_profile\":\"console-demo-v1\"}')
         ON CONFLICT (domain) DO NOTHING",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<Text, _>(DOMAIN)
    .bind::<Text, _>(PublicIdKind::Tenant.encode(id.as_u128()))
    .execute(conn)?;
    let demo: ExistingFixture = sql_query(
        "SELECT id, coalesce(config->>'mp_seed_profile' = 'console-demo-v1', false)
                    AND state = 'active' AS matches_fixture
         FROM public.tenants WHERE domain = $1",
    )
    .bind::<Text, _>(DOMAIN)
    .get_result(conn)?;
    if !demo.matches_fixture {
        return Err(SeedError::Conflict(DOMAIN.into()));
    }
    sql_query(
        "INSERT INTO public.tenants (id, name, domain) VALUES ($1, 'System', 'console-system.demo.invalid')
         ON CONFLICT (id) DO NOTHING",
    )
    .bind::<SqlUuid, _>(Uuid::nil())
    .execute(conn)?;
    let system: ExistingFixture = sql_query(
        "SELECT id, state = 'active' AS matches_fixture FROM public.tenants WHERE id = $1",
    )
    .bind::<SqlUuid, _>(Uuid::nil())
    .get_result(conn)?;
    if !system.matches_fixture {
        return Err(SeedError::Conflict("system tenant".into()));
    }
    Ok(demo.id)
}

/// Registers the tenant console host without adopting a domain owned by another tenant.
fn ensure_console_domain(conn: &mut PgConnection, tenant: Uuid) -> Result<(), SeedError> {
    sql_query(
        "INSERT INTO mp_saas.tenant_domain (tenant_id, kind, domain, state, verify_token)
         VALUES ($1, 'console', $2, 'active', 'console-demo') ON CONFLICT DO NOTHING",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(DOMAIN)
    .execute(conn)?;
    let found: ExistingFixture = sql_query(
        "SELECT tenant_id AS id, kind = 'console' AND state = 'active' AS matches_fixture
         FROM mp_saas.tenant_domain WHERE domain = $1",
    )
    .bind::<Text, _>(DOMAIN)
    .get_result(conn)?;
    if found.id != tenant || !found.matches_fixture {
        return Err(SeedError::Conflict(DOMAIN.into()));
    }
    Ok(())
}

/// Produces the unique seeded username's email without depending on a real mail domain.
fn fixture_email(account: &Account) -> String {
    format!("{}@{DOMAIN}", account.username)
}

/// Creates a principal and its role binding without replacing an existing password or MFA enrollment.
fn ensure_account(
    conn: &mut PgConnection,
    tenant: Uuid,
    account: &Account,
) -> Result<i64, SeedError> {
    let email = fixture_email(account);
    let existing: Option<ExistingAccount> = sql_query(
        "SELECT id, public_id = $3 AND account_kind = $4 AND email = $5
                    AND is_active AND deleted_at IS NULL AS matches_fixture
         FROM public.users WHERE tenant_id = $1 AND username = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(account.username)
    .bind::<SqlUuid, _>(account.public_id)
    .bind::<Text, _>(account.kind)
    .bind::<Text, _>(&email)
    .get_result(conn)
    .optional()?;
    let id = match existing {
        Some(row) if row.matches_fixture => row.id,
        Some(_) => return Err(SeedError::Conflict(account.username.into())),
        None => {
            let id = 1 + (rand::random::<i64>() & ((1_i64 << 62) - 1));
            let hash = hash_password_internal("local_dev_only")
                .map_err(|_| SeedError::Setup("could not hash the console demo password"))?;
            sql_query(
                "INSERT INTO public.users (id, tenant_id, username, email, password_hash, account_kind, public_id)
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
            )
            .bind::<BigInt, _>(id)
            .bind::<SqlUuid, _>(tenant)
            .bind::<Text, _>(account.username)
            .bind::<Text, _>(email)
            .bind::<Text, _>(hash)
            .bind::<Text, _>(account.kind)
            .bind::<SqlUuid, _>(account.public_id)
            .execute(conn)?;
            id
        }
    };
    let domain = if account.kind == "operator" {
        "*".into()
    } else {
        tenant.to_string()
    };
    sql_query(
        "INSERT INTO public.casbin_rule (ptype, v0, v1, v2)
         SELECT 'g', $1, $2, $3 WHERE NOT EXISTS (
           SELECT 1 FROM public.casbin_rule WHERE ptype = 'g' AND v0 = $1 AND v1 = $2 AND v2 = $3
         )",
    )
    .bind::<Text, _>(format!("u:{id}"))
    .bind::<Text, _>(account.role)
    .bind::<Text, _>(domain)
    .execute(conn)?;
    Ok(id)
}

/// Creates or verifies the developer's existing demo organization and owner membership.
fn ensure_organization(
    conn: &mut PgConnection,
    tenant: Uuid,
    owner: i64,
) -> Result<Uuid, SeedError> {
    let id = Uuid::now_v7();
    sql_query(
        "INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
         VALUES ($1, $2, $3, $4, $5, 'active') ON CONFLICT (tenant_id, name) DO NOTHING",
    )
    .bind::<SqlUuid, _>(id)
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(PublicIdKind::DeveloperOrg.encode(id.as_u128()))
    .bind::<Text, _>(ORG_NAME)
    .bind::<BigInt, _>(owner)
    .execute(conn)?;
    let org: ExistingFixture = sql_query(
        "SELECT id, owner_user_id = $3 AND state = 'active' AS matches_fixture
         FROM mp_developer.developer_org WHERE tenant_id = $1 AND name = $2",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<Text, _>(ORG_NAME)
    .bind::<BigInt, _>(owner)
    .get_result(conn)?;
    if !org.matches_fixture {
        return Err(SeedError::Conflict(ORG_NAME.into()));
    }
    ensure_membership(conn, org.id, owner, "owner")?;
    Ok(org.id)
}

/// Installs a demo developer membership and rejects conflicting role or state changes.
fn ensure_membership(
    conn: &mut PgConnection,
    organization: Uuid,
    user: i64,
    role: &str,
) -> Result<(), SeedError> {
    sql_query(
        "INSERT INTO mp_developer.developer_member (org_id, user_id, role)
         VALUES ($1, $2, $3) ON CONFLICT (org_id, user_id) DO NOTHING",
    )
    .bind::<SqlUuid, _>(organization)
    .bind::<BigInt, _>(user)
    .bind::<Text, _>(role)
    .execute(conn)?;
    let membership: ExistingFixture = sql_query(
        "SELECT org_id AS id, role = $3 AND state = 'active' AS matches_fixture
         FROM mp_developer.developer_member WHERE org_id = $1 AND user_id = $2",
    )
    .bind::<SqlUuid, _>(organization)
    .bind::<BigInt, _>(user)
    .bind::<Text, _>(role)
    .get_result(conn)?;
    if !membership.matches_fixture {
        return Err(SeedError::Conflict(format!("developer {role} membership")));
    }
    Ok(())
}

/// Writes the non-constant menu rows in parent-first order with the existing database model.
fn ensure_menus(
    conn: &mut PgConnection,
    tenant: Option<Uuid>,
    seed: &MenuSeed,
) -> Result<usize, SeedError> {
    let mut ids = HashMap::new();
    for route in seed.routes.iter().filter(|route| !route.constant) {
        let parent = match route.parent.as_deref() {
            Some(key) => *ids
                .get(key)
                .ok_or(SeedError::Setup("missing console menu parent"))?,
            None => 0,
        };
        let id = ensure_menu(conn, tenant, &seed.surface, route, parent)?;
        ids.insert(route.key.as_str(), id);
    }
    Ok(ids.len())
}

/// Accepts an equivalent seed row and rejects conflicting route names or paths without overwriting.
fn ensure_menu(
    conn: &mut PgConnection,
    tenant: Option<Uuid>,
    surface: &str,
    route: &MenuEntry,
    parent: i32,
) -> Result<i32, SeedError> {
    let found: Vec<ExistingMenu> = sql_query(
        "SELECT id, name = $3 AND title = $3 AND path = $4 AND parent_id = $5 AND status = 1
                    AND icon IS NOT DISTINCT FROM $6 AND order_no = $7 AND hide_menu = $8
                    AND permission_code IS NOT DISTINCT FROM $9
                    AND component IS NOT DISTINCT FROM $10 AND redirect IS NOT DISTINCT FROM $11 AS matches_fixture
         FROM public.routers WHERE tenant_id IS NOT DISTINCT FROM $1 AND surface = $2
           AND deleted_at IS NULL AND (name = $3 OR path = $4) LIMIT 2",
    )
    .bind::<Nullable<SqlUuid>, _>(tenant)
    .bind::<Text, _>(surface)
    .bind::<Text, _>(&route.key)
    .bind::<Text, _>(&route.path)
    .bind::<Integer, _>(parent)
    .bind::<Text, _>(&route.icon)
    .bind::<Integer, _>(route.order)
    .bind::<Bool, _>(route.hide_in_menu)
    .bind::<Nullable<Text>, _>(route.permission_code.as_deref())
    .bind::<Text, _>(&route.component)
    .bind::<Nullable<Text>, _>(route.redirect.as_deref())
    .load(conn)?;
    match found.as_slice() {
        [row] if row.matches_fixture => return Ok(row.id),
        [] => {}
        _ => return Err(SeedError::Conflict(format!("{surface}/{}", route.key))),
    }
    let row: ExistingMenu = sql_query(
        "INSERT INTO public.routers
           (tenant_id, surface, name, path, parent_id, icon, order_no, hide_menu, permission_code, component, redirect, title)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $3) RETURNING id, true AS matches_fixture",
    )
    .bind::<Nullable<SqlUuid>, _>(tenant)
    .bind::<Text, _>(surface)
    .bind::<Text, _>(&route.key)
    .bind::<Text, _>(&route.path)
    .bind::<Integer, _>(parent)
    .bind::<Text, _>(&route.icon)
    .bind::<Integer, _>(route.order)
    .bind::<Bool, _>(route.hide_in_menu)
    .bind::<Nullable<Text>, _>(route.permission_code.as_deref())
    .bind::<Text, _>(&route.component)
    .bind::<Nullable<Text>, _>(route.redirect.as_deref())
    .get_result(conn)?;
    Ok(row.id)
}
