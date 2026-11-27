//! Per-migration contract tests (ops/cicd-and-migrations.md §6.2 "测试", f2 tasks 6.3–6.6): empty database up,
//! the migration's objects and constraints present, RLS in force after roles.sql + rls.sql, `down` reverts it
//! (with every later migration) and a second `up` restores it.
//!   scripts/migrate/test-env.sh run -- cargo test -p mp-migrations --test migration_contract_test -- --ignored --test-threads=1
// Core-set contract for the default build: an im build also requires the im set in `check`, which the im
// suite covers (tests/im_baseline_live.rs, tools/mp-migrate/tests/exit_code.rs).
#![cfg(not(feature = "im"))]

mod common;

use common::*;
use mp_migrations::runner::{self, MigrationSet};

/// `seq` = migration number (0000 → 0). `present` must hold after up, `gone` after reverting `seq`.
fn contract(seq: usize, present: &[&str], gone: &[&str]) {
    fresh_up();
    assert_all(present);
    revert_to(seq);
    assert_all(gone);
    let r = runner::up(&migrator_url(), MigrationSet::Core).expect("up after down");
    assert_eq!(r.applied, migration_versions("core")[seq..]);
    assert_all(present);
    runner::check(&service_url()).expect("ready after up → down → up");
}

/// Backfill the initial grant and ensure downgrade cannot restore narrowed authority.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0056_sdk_refresh_scope_preserves_scope_attenuation() {
    fresh_up();
    revert_to(56);
    exec(
        "INSERT INTO mp_auth.authorization_code
           (id, code_hash, tenant_id, user_id, device_key_id, client_id, scopes,
            code_challenge, expires_at, state)
         VALUES ('00000000-0000-0000-0000-000000000056', decode(repeat('58',32),'hex'),
            '00000000-0000-0000-0000-000000000001', '00000000-0000-0000-0000-000000000002',
            '00000000-0000-0000-0000-000000000003', 'mp_app_00000000000000000000000056.sdk',
            ARRAY['im.session','offline_access'], repeat('A',43), now() + interval '60 seconds', 'consumed');
         INSERT INTO mp_auth.refresh_family
           (id, tenant_id, user_id, device_key_id, client_id, origin_code_id, absolute_expires_at)
         SELECT id, tenant_id, user_id, device_key_id, client_id, id, now() + interval '30 days'
         FROM mp_auth.authorization_code;
         INSERT INTO mp_auth.access_token
           (token_hash, tenant_id, kind, user_id, client_id, scopes, refresh_family_id, expires_at)
         SELECT decode(repeat('59',32),'hex'), tenant_id, 'user', user_id,
           client_id, ARRAY['im.session'], id, now() + interval '900 seconds' FROM mp_auth.refresh_family;",
    );
    let r = runner::up(&migrator_url(), MigrationSet::Core).expect("backfill SDK scope");
    assert_eq!(r.applied, migration_versions("core")[56..]);
    assert_all(&[
        "(SELECT sdk_scopes = ARRAY['im.session','offline_access'] FROM mp_auth.refresh_family)",
    ]);
    exec("UPDATE mp_auth.refresh_family SET generation = 1, sdk_scopes = ARRAY['im.session']");
    revert_to(56);
    assert_all(&[
        "(SELECT state = 'revoked' AND revoked_reason = 'sdk_scope_rollback' FROM mp_auth.refresh_family)",
        "(SELECT revoked_at IS NOT NULL FROM mp_auth.access_token)",
    ]);
    runner::up(&migrator_url(), MigrationSet::Core).expect("reapply SDK scope");
    assert_all(&["(SELECT state = 'revoked' AND sdk_scopes IS NULL FROM mp_auth.refresh_family)"]);
    runner::check(&service_url()).expect("ready after SDK scope reapply");
}

/// Locates SDK access tokens and refresh families by the code that originally authorized them.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0055_sdk_code_access_origin_contract() {
    let column = "EXISTS (SELECT 1 FROM pg_attribute
        WHERE attrelid = 'mp_auth.access_token'::regclass
          AND attname = 'origin_code_id' AND atttypid = 'uuid'::regtype AND NOT attisdropped)";
    contract(
        55,
        &[
            column,
            "to_regclass('mp_auth.ix_access_token_live_code_origin') IS NOT NULL",
            "to_regclass('mp_auth.ix_refresh_family_live_code_origin') IS NOT NULL",
        ],
        &[
            &format!("NOT ({column})"),
            "to_regclass('mp_auth.ix_access_token_live_code_origin') IS NULL",
            "to_regclass('mp_auth.ix_refresh_family_live_code_origin') IS NULL",
        ],
    );
}

/// Distribution alone can lock a scoped public key without table privileges.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0054_manifest_rotation_authority_contract() {
    let function = "mp_dist.lock_manifest_rotation_device(uuid,uuid,uuid)";
    contract(
        54,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{function}'::regprocedure)"),
            &format!("has_function_privilege('mp_dist_app', '{function}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_readonly', '{function}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_app', '{function}', 'EXECUTE')"),
            "NOT has_column_privilege('mp_dist_app', 'mp_auth.device_key', 'public_key', 'SELECT')",
            &format!("mp_dist.lock_manifest_rotation_device('00000000-0000-0000-0000-000000000054', '00000000-0000-0000-0000-000000000054', '00000000-0000-0000-0000-000000000054') IS NULL"),
        ],
        &[
            &format!("to_regprocedure('{function}') IS NULL"),
            "to_regprocedure('mp_dist.rotate_manifest_token(uuid,uuid,uuid,bytea,timestamptz)') IS NOT NULL",
        ],
    );
}

/// Reverting removes only deletion markers and preserves active encrypted credentials.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0053_push_credential_revision_preserves_active_material_on_revert() {
    let not_null = "(SELECT attnotnull FROM pg_attribute
                     WHERE attrelid = 'mp_identity.push_credential'::regclass
                       AND attname = 'credential_enc')";
    fresh_up();
    assert_all(&[&format!("NOT {not_null}")]);
    exec(
        "INSERT INTO mp_identity.push_credential (host_app_id, provider, credential_enc, revision)
         VALUES ('00000000-0000-0000-0000-000000000053', 'apns', decode('1234', 'hex'), 2),
                ('00000000-0000-0000-0000-000000000053', 'harmony', NULL, 3)",
    );
    revert_to(53);
    assert_all(&[
        not_null,
        "(SELECT count(*) = 1 AND bool_and(provider = 'apns' AND revision = 2
                 AND credential_enc = decode('1234', 'hex')) FROM mp_identity.push_credential)",
    ]);
    let up = runner::up(&migrator_url(), MigrationSet::Core).expect("reapply credential revision");
    assert_eq!(up.applied, migration_versions("core")[53..]);
    assert_all(&[&format!("NOT {not_null}")]);
    runner::check(&service_url()).expect("ready after credential revision migration reapply");
}

/// Publishes only eligible device certificate public keys and reverts the capability cleanly.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0049_device_certificate_public_key_contract_test() {
    let keys = "mp_auth.device_certificate_public_keys(timestamptz,text)";
    contract(
        49,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{keys}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{keys}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{keys}', 'EXECUTE')"),
        ],
        &[&format!("to_regprocedure('{keys}') IS NULL")],
    );
}

/// Limits device certificate status to auth roles and restores its lookup index on reapply.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0048_device_certificate_status_contract_test() {
    let status =
        "mp_auth.read_device_certificate_status(uuid,uuid,uuid,uuid,bytea,timestamptz,timestamptz)";
    let index = "mp_auth.ix_revocation_job_device_certificate";
    contract(
        48,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{status}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{status}', 'EXECUTE')"),
            &format!("has_function_privilege('mp_auth_readonly', '{status}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{status}', 'EXECUTE')"),
            &exists(index),
        ],
        &[
            &format!("to_regprocedure('{status}') IS NULL"),
            &format!("to_regclass('{index}') IS NULL"),
        ],
    );
}

/// Restricts anonymous issuer lookup to the auth application role.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0047_oauth_issuer_resolution_contract_test() {
    let resolver = "mp_auth.resolve_oauth_issuer(text,text)";
    contract(
        47,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{resolver}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{resolver}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{resolver}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{resolver}', 'EXECUTE')"),
        ],
        &[&format!("to_regprocedure('{resolver}') IS NULL")],
    );
}

/// Restricts device certificate authority resolution to the auth application role.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0046_device_certificate_authority_contract_test() {
    let authority = "mp_auth.read_device_certificate_authority(bytea,timestamptz)";
    contract(
        46,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{authority}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{authority}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{authority}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{authority}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_auth_app', 'mp_saas.tenant_settings', 'SELECT')",
        ],
        &[&format!("to_regprocedure('{authority}') IS NULL")],
    );
}

/// Recognizes the completion trigger on the revocation queue and reverts it cleanly.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0045_revocation_completion_notification_contract_test() {
    let function = "mp_auth.notify_revocation_done()";
    let trigger =
        "EXISTS (SELECT FROM pg_trigger WHERE tgrelid = 'mp_auth.revocation_job'::regclass
                            AND tgname = 'revocation_job_notify_done' AND NOT tgisinternal)";
    contract(
        45,
        &[
            trigger,
            &format!("to_regprocedure('{function}') IS NOT NULL"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{function}', 'EXECUTE')"),
        ],
        &[
            &format!("NOT {trigger}"),
            &format!("to_regprocedure('{function}') IS NULL"),
        ],
    );
}

/// Replaces the R8-only pending-job index with an index covering both async causes.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0044_tenant_revocation_worker_contract_test() {
    let host_pending = "mp_auth.ix_revocation_job_pending_host";
    let oauth_pending = "mp_auth.ix_revocation_job_pending_oauth";
    let active_families = "mp_auth.ix_refresh_family_active_tenant";
    contract(
        44,
        &[
            &format!("to_regclass('{host_pending}') IS NULL"),
            &exists(oauth_pending),
            &exists(active_families),
        ],
        &[
            &exists(host_pending),
            &format!("to_regclass('{oauth_pending}') IS NULL"),
            &format!("to_regclass('{active_families}') IS NULL"),
        ],
    );
}

/// Lets the scoped identity transaction enqueue R8 without general auth writes.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0043_host_suspension_enqueue_contract_test() {
    let enqueue = "mp_identity.enqueue_host_suspension(uuid,uuid)";
    contract(
        43,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{enqueue}'::regprocedure)"),
            &format!("has_function_privilege('mp_identity_app', '{enqueue}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_identity_readonly', '{enqueue}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_app', '{enqueue}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_identity_app', 'mp_auth.revocation_job', 'INSERT')",
        ],
        &[&format!("to_regprocedure('{enqueue}') IS NULL")],
    );
}

/// Restricts pending-job manifest revocation to the fenced auth worker role.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0042_host_revocation_worker_contract_test() {
    let revoke = "mp_dist.revoke_host_manifest_for_job(bigint,timestamptz)";
    let pending = "mp_auth.ix_revocation_job_pending_host";
    let shared_pending = "mp_auth.ix_revocation_job_pending_oauth";
    let manifests = "mp_dist.ix_manifest_token_live_host";
    contract(
        42,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{revoke}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_worker', '{revoke}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_app', '{revoke}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{revoke}', 'EXECUTE')"),
            &format!("({} OR {})", exists(pending), exists(shared_pending)),
            &exists(manifests),
        ],
        &[
            &format!("to_regprocedure('{revoke}') IS NULL"),
            &format!("to_regclass('{pending}') IS NULL"),
            &format!("to_regclass('{shared_pending}') IS NULL"),
            &format!("to_regclass('{manifests}') IS NULL"),
        ],
    );
}

/// Keeps the R2 cross-domain delete scoped to the auth role and indexes live user credentials.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0041_terminal_user_revocation_contract_test() {
    let revoke = "mp_auth.delete_disabled_user_host_sessions(uuid,uuid)";
    let user_tokens = "mp_auth.ix_access_token_live_tenant_user";
    let user_sessions = "mp_auth.ix_device_session_live_tenant_user";
    contract(
        41,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{revoke}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{revoke}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{revoke}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{revoke}', 'EXECUTE')"),
            &exists(user_tokens),
            &exists(user_sessions),
        ],
        &[
            &format!("to_regprocedure('{revoke}') IS NULL"),
            &format!("to_regclass('{user_tokens}') IS NULL"),
            &format!("to_regclass('{user_sessions}') IS NULL"),
        ],
    );
}

/// Keeps R5 session deletion behind the auth role's scoped routine.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0040_host_session_revocation_contract_test() {
    let revoke = "mp_auth.delete_host_user_sessions(uuid,uuid,uuid)";
    let lookup = "mp_auth.find_host_user_session(uuid,uuid,bytea,uuid,timestamptz)";
    contract(
        40,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{revoke}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{revoke}', 'EXECUTE')"),
            &format!("has_function_privilege('mp_auth_app', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{revoke}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_auth_app', 'mp_dist.host_session', 'DELETE')",
        ],
        &[
            &format!("to_regprocedure('{revoke}') IS NULL"),
            &format!("to_regprocedure('{lookup}') IS NULL"),
        ],
    );
}

/// Restores a verifiable association from an existing device session and keeps row locks scoped.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0039_device_host_binding_contract_test() {
    let lookup = "mp_auth.lock_host_user_session(uuid,uuid,bytea,uuid,timestamptz)";
    let binding = "EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'mp_auth.device_key'::regclass
                           AND attname = 'bound_host_session_id' AND NOT attisdropped)";
    contract(
        39,
        &[
            binding,
            &format!("(SELECT prosecdef FROM pg_proc WHERE oid = '{lookup}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{lookup}', 'EXECUTE')"),
        ],
        &[
            &format!("NOT {binding}"),
            &format!("to_regprocedure('{lookup}') IS NULL"),
        ],
    );
    revert_to(39);
    let tenant = "21000000-0000-0000-0000-000000000001";
    let host = "21000000-0000-0000-0000-000000000002";
    let user = "21000000-0000-0000-0000-000000000003";
    let legacy_device = "21000000-0000-0000-0000-000000000004";
    let session = "21000000-0000-0000-0000-000000000005";
    exec(&format!(
        "INSERT INTO public.tenants(id,name,domain) VALUES ('{tenant}','Legacy','legacy-binding.example');
         INSERT INTO mp_identity.host_app (id,tenant_id,host_ref,name,platforms)
           VALUES ('{host}','{tenant}','legacy-binding-host','Legacy',ARRAY['web']);
         INSERT INTO mp_auth.mp_user (id,tenant_id,user_ref,source,host_app_id,host_user_id)
           VALUES ('{user}','{tenant}','legacy-binding-user','host','{host}','fixture');
         INSERT INTO mp_dist.host_session(id,tenant_id,host_app_id,host_user_id,token_hash,expires_at,user_id)
           VALUES ('{session}','{tenant}','{host}','fixture',decode(repeat('11',32),'hex'),now()+interval '2 hours','{user}');
         INSERT INTO mp_auth.device_key(id,tenant_id,host_app_id,device_hash,public_key,user_id)
           VALUES ('{legacy_device}','{tenant}','{host}',decode(repeat('22',32),'hex'),decode(repeat('33',32),'hex'),'{user}');
         INSERT INTO mp_auth.device_session(token_hash,tenant_id,device_key_id,user_id,host_session_id,expires_at)
           VALUES (decode(repeat('44',32),'hex'),'{tenant}','{legacy_device}','{user}','{session}',now()+interval '1 hour');"
    ));
    runner::up(&migrator_url(), MigrationSet::Core).expect("recover legacy binding");
    assert_all(&[&format!(
        "(SELECT bound_host_session_id = '{session}' FROM mp_auth.device_key WHERE id = '{legacy_device}')"
    )]);
}

/// Hosts can persist avatars and issue scoped credentials through a narrow auth routine.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0038_host_user_session_contract_test() {
    let issue = "mp_auth.issue_host_user_session(uuid,uuid,uuid,bytea,timestamptz,timestamptz)";
    let avatar = "EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'mp_auth.mp_user'::regclass
                          AND attname = 'avatar_url' AND atttypid = 'text'::regtype AND NOT attisdropped)";
    contract(
        38,
        &[
            avatar,
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{issue}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{issue}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{issue}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_auth_app', 'mp_dist.host_session', 'INSERT,UPDATE,DELETE')",
        ],
        &[
            &format!("NOT {avatar}"),
            &format!("to_regprocedure('{issue}') IS NULL"),
        ],
    );
}

/// Device registration can lock live authority and issue tokens without cross-domain writes.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0036_device_registration_authority_contract_test() {
    let lock = "mp_auth.lock_device_registration_host(uuid,uuid)";
    let issue = "mp_dist.issue_manifest_token(uuid,uuid,uuid,bytea,timestamptz)";
    contract(
        36,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{lock}'::regprocedure)"),
            &format!("has_function_privilege('mp_auth_app', '{lock}', 'EXECUTE')"),
            &format!("has_function_privilege('mp_auth_app', '{issue}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_app', '{lock}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_readonly', '{lock}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_auth_app', 'mp_dist.manifest_token', 'SELECT,INSERT,UPDATE')",
            "NOT has_column_privilege('mp_auth_app', 'mp_identity.host_app', 'state', 'UPDATE')",
        ],
        &[
            &format!("to_regprocedure('{lock}') IS NULL"),
            &format!("NOT has_function_privilege('mp_auth_app', '{issue}', 'EXECUTE')"),
            "to_regprocedure('mp_auth.revoke_device_manifest_credentials(uuid,uuid,uuid,timestamptz)') IS NOT NULL",
        ],
    );
}

/// Pre-authentication can read one wrapped host key without granting base-table access.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0031_host_signing_key_lookup_contract_test() {
    let lookup = "mp_dist.lookup_host_signing_key(text,timestamptz)";
    contract(
        31,
        &[
            &format!("(SELECT prosecdef AND proconfig @> ARRAY['search_path=pg_catalog'] FROM pg_proc WHERE oid = '{lookup}'::regprocedure)"),
            &format!("has_function_privilege('mp_dist_app', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_readonly', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_identity_app', '{lookup}', 'EXECUTE')"),
            "NOT has_column_privilege('mp_dist_app', 'mp_identity.host_app_key', 'sign_key_enc', 'SELECT')",
            "NOT has_column_privilege('mp_dist_app', 'mp_identity.host_app_key', 'secret_hash', 'SELECT')",
        ],
        &[
            &format!("to_regprocedure('{lookup}') IS NULL"),
            &exists("mp_identity.host_app_key"),
            "to_regprocedure('mp_dist.lookup_manifest_context(bytea,timestamptz)') IS NOT NULL",
        ],
    );
}

/// Manifest context is available to the distribution application role through its exact lookup.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0030_manifest_token_context_contract_test() {
    let context = "mp_dist.lookup_manifest_context(bytea,timestamptz)";
    let lookup = "mp_dist.lookup_manifest_token(bytea,timestamptz)";
    contract(
        30,
        &[
            &format!("has_function_privilege('mp_dist_app', '{context}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_readonly', '{context}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_app', '{context}', 'EXECUTE')"),
            "NOT has_column_privilege('mp_dist_app', 'mp_auth.device_key', 'device_hash', 'SELECT')",
        ],
        &[
            &format!("to_regprocedure('{context}') IS NULL"),
            &format!("to_regprocedure('{lookup}') IS NOT NULL"),
            &exists("mp_dist.manifest_token"),
        ],
    );
}

/// Rotation and digest lookup preserve the restricted distribution role and roll back cleanly.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0029_manifest_token_lifecycle_contract_test() {
    let rotate = "mp_dist.rotate_manifest_token(uuid,uuid,uuid,bytea,timestamptz)";
    let lookup = "mp_dist.lookup_manifest_token(bytea,timestamptz)";
    contract(
        29,
        &[
            &format!("has_function_privilege('mp_dist_app', '{rotate}', 'EXECUTE')"),
            &format!("has_function_privilege('mp_dist_app', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_readonly', '{lookup}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_auth_app', '{rotate}', 'EXECUTE')"),
            &exists("mp_dist.ix_manifest_token_device"),
            &exists("mp_dist.manifest_token_issue_order"),
        ],
        &[
            &format!("to_regprocedure('{rotate}') IS NULL"),
            &format!("to_regprocedure('{lookup}') IS NULL"),
            "to_regclass('mp_dist.manifest_token_issue_order') IS NULL",
            &exists("mp_dist.manifest_token"),
            &exists("mp_dist.ix_manifest_token_device"),
        ],
    );
}

/// Issuance is reversible and does not grant access to device or host writes.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0028_manifest_token_issuance_contract_test() {
    let function = "mp_dist.issue_manifest_token(uuid,uuid,uuid,bytea,timestamptz)";
    contract(
        28,
        &[
            &format!("(SELECT prosecdef FROM pg_proc WHERE oid = '{function}'::regprocedure)"),
            &format!("has_function_privilege('mp_dist_app', '{function}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_dist_readonly', '{function}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_dist_app', 'mp_auth.device_key', 'UPDATE')",
            "NOT has_table_privilege('mp_dist_app', 'mp_identity.host_app', 'UPDATE')",
        ],
        &[
            &format!("to_regprocedure('{function}') IS NULL"),
            &exists("mp_dist.manifest_token"),
            &exists("mp_dist.ix_manifest_token_device"),
        ],
    );
}

/// Archive completion and the composite reader are scoped to the platform worker.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0027_audit_archive_integrity_contract_test() {
    let complete = "mp_platform.complete_audit_partition_archive(regclass,text,bigint)";
    let read = "mp_platform.read_audit_partition_page(regclass,bigint,timestamptz,integer)";
    contract(
        27,
        &[
            &format!("(SELECT prosecdef FROM pg_proc WHERE oid = '{complete}'::regprocedure)"),
            &format!("(SELECT prosecdef FROM pg_proc WHERE oid = '{read}'::regprocedure)"),
            &format!("has_function_privilege('mp_platform_worker', '{complete}', 'EXECUTE')"),
            &format!("has_function_privilege('mp_platform_worker', '{read}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_platform_app', '{complete}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_audit_app', '{read}', 'EXECUTE')"),
            "NOT has_function_privilege('mp_platform_worker',
             'mp_platform.record_audit_partition_archive(regclass,text)', 'EXECUTE')",
        ],
        &[
            &format!("to_regprocedure('{complete}') IS NULL"),
            &format!("to_regprocedure('{read}') IS NULL"),
            "has_function_privilege('mp_platform_worker',
             'mp_platform.record_audit_partition_archive(regclass,text)', 'EXECUTE')",
            &exists("mp_platform.audit_partition_archive"),
            &exists("mp_audit.audit_log"),
        ],
    );
}

/// The queue function can be upgraded and reverted without changing either source table.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0026_audit_mirror_queue_contract_test() {
    let function = "mp_audit.enqueue_mirror(uuid,bigint,timestamptz,text)";
    contract(
        26,
        &[
            &format!("(SELECT prosecdef FROM pg_proc WHERE oid = '{function}'::regprocedure)"),
            &format!("has_function_privilege('mp_identity_app', '{function}', 'EXECUTE')"),
            &format!("NOT has_function_privilege('mp_identity_readonly', '{function}', 'EXECUTE')"),
            "NOT has_table_privilege('mp_identity_app', 'mp_platform.async_job', 'INSERT')",
        ],
        &[
            &format!("to_regprocedure('{function}') IS NULL"),
            &exists("mp_audit.audit_log"),
            &exists("mp_platform.async_job"),
        ],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0000_contract_test() {
    contract(
        0,
        &[
            "substring(mp_platform.uuid_v7()::text, 15, 1) = '7'",
            "mp_platform.uuid_v7('2020-01-01') < mp_platform.uuid_v7('2030-01-01')",
            "to_regtype('mp_platform.sha256') IS NOT NULL AND to_regtype('mp_platform.environment') IS NOT NULL",
            "to_regprocedure('mp_platform.touch_updated_at()') IS NOT NULL",
            &exists("mp_platform.idempotency_key"),
            &exists("mp_platform.platform_settings"),
            &exists("mp_platform.worker_lease"),
            &exists("mp_platform.async_job"),
            &policy("mp_platform.idempotency_key", "p_tenant_isolation"),
            &policy("mp_platform.async_job", "p_worker_all"),
            "EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'mp_platform.platform_settings'::regclass AND tgname = 'trg_touch_updated_at')",
        ],
        &["to_regnamespace('mp_platform') IS NULL", "to_regclass('public.tenants') IS NULL"],
    );
    let e = rejected("SELECT '\\x00'::bytea::mp_platform.sha256");
    assert!(e.contains("sha256_check"), "{e}");
    let e = rejected("SELECT 'staging'::mp_platform.environment");
    assert!(e.contains("environment_check"), "{e}");
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0001_contract_test() {
    contract(
        1,
        &[
            &exists("public.tenants"),
            &exists("public.users"),
            &exists("public.routers"),
            &exists("public.casbin_rule"),
            &exists("public.files"),
            &exists("public.auth_refresh_sessions"),
            &exists("public.auth_session_outbox"),
            "to_regclass('public.audit_logs') IS NULL AND to_regclass('public.documents') IS NULL AND to_regclass('public.admin_logs') IS NULL",
            "EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'public.users'::regclass AND attname = 'public_id' AND attnotnull)",
            "EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'public.tenants'::regclass AND attname = 'tenant_ref')",
            "EXISTS (SELECT 1 FROM pg_attribute WHERE attrelid = 'public.routers'::regclass AND attname = 'surface')",
            &exists("public.ix_files_app_owner"),
            &policy("public.users", "p_tenant_isolation"),
            &policy("public.files", "p_tenant_isolation"),
            &policy("public.auth_session_outbox", "p_tenant_isolation"),
            &policy("public.tenants", "p_tenant_isolation"),
        ],
        &["to_regclass('public.tenants') IS NULL", "to_regclass('public.files') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0002_contract_test() {
    contract(
        2,
        &[
            &exists("mp_saas.tenant_plan"),
            &exists("mp_saas.tenant_settings"),
            &exists("mp_saas.tenant_domain"),
            &exists("mp_saas.tenant_application"),
            &exists("mp_saas.tenant_i18n_override"),
            &exists("mp_saas.featured_slot"),
            &exists("mp_saas.quota_usage"),
            &policy("mp_saas.tenant_settings", "p_tenant_isolation"),
            "NOT (SELECT relrowsecurity FROM pg_class WHERE oid = 'mp_saas.tenant_plan'::regclass)",
        ],
        &["to_regnamespace('mp_saas') IS NULL"],
    );
    let e =
        rejected("INSERT INTO mp_saas.tenant_plan (name, platform_sample_ratio) VALUES ('p', 101)");
    assert!(e.contains("platform_sample_ratio"), "{e}");
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0003_contract_test() {
    contract(
        3,
        &[
            &exists("mp_identity.host_app"),
            &exists("mp_identity.host_app_key"),
            &exists("mp_identity.host_app_admin"),
            &exists("mp_identity.push_credential"),
            &exists("mp_identity.ix_host_key_lookup"),
            &policy("mp_identity.host_app", "p_tenant_isolation"),
            &policy("mp_identity.host_app_key", "p_tenant_isolation"),
            &policy("mp_identity.push_credential", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_identity') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0004_contract_test() {
    contract(
        4,
        &[
            &exists("mp_developer.developer_org"),
            &exists("mp_developer.developer_member"),
            &exists("mp_developer.member_invite"),
            &exists("mp_developer.ux_org_single_owner"),
            &policy("mp_developer.developer_member", "p_tenant_isolation"),
            &policy("mp_developer.member_invite", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_developer') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0005_contract_test() {
    contract(
        5,
        &[
            "EXISTS (SELECT 1 FROM pg_extension WHERE extname = 'pg_trgm')",
            "(SELECT a.amname FROM pg_class c JOIN pg_am a ON a.oid = c.relam WHERE c.oid = 'mp_miniapp.ix_miniapp_name_trgm'::regclass) = 'gin'",
            &exists("mp_miniapp.miniapp"),
            &exists("mp_miniapp.miniapp_i18n"),
            &exists("mp_miniapp.package_artifact"),
            &exists("mp_miniapp.miniapp_version"),
            &exists("mp_miniapp.capability_request"),
            &exists("mp_miniapp.alias_history"),
            &exists("mp_miniapp.scan_rule"),
            &exists("mp_miniapp.scan_report"),
            &policy("mp_miniapp.miniapp_i18n", "p_tenant_isolation"),
            &policy("mp_miniapp.scan_report", "p_tenant_isolation"),
            &policy("mp_miniapp.miniapp", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_miniapp') IS NULL"],
    );
}

const VERSION_FIXTURE: &str = "INSERT INTO public.tenants (id, name, domain) VALUES ('11111111-1111-1111-1111-111111111111', 'a', 'a.example');
     INSERT INTO public.users (id, tenant_id, username, email, password_hash) VALUES (7, '11111111-1111-1111-1111-111111111111', 'u', 'u@a', 'x');
     INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id) VALUES ('33333333-3333-3333-3333-333333333333', '11111111-1111-1111-1111-111111111111', 'o1', 'o', 7);
     INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name) VALUES ('44444444-4444-4444-4444-444444444444', '11111111-1111-1111-1111-111111111111', '33333333-3333-3333-3333-333333333333', 'mp_app_1', 'm');
     INSERT INTO mp_miniapp.package_artifact (id, tenant_id, miniapp_id, storage_key, sha256, size_bytes, main_size_bytes, file_count, app_config, pages, uploaded_by)
       VALUES ('55555555-5555-5555-5555-555555555555', '11111111-1111-1111-1111-111111111111', '44444444-4444-4444-4444-444444444444', 'k', decode(repeat('ab', 32), 'hex'), 1, 1, 1, '{}', '{}', 7);
     INSERT INTO mp_miniapp.miniapp_version (id, tenant_id, miniapp_id, version_name, package_id, submitted_by)
       VALUES ('66666666-6666-6666-6666-666666666666', '11111111-1111-1111-1111-111111111111', '44444444-4444-4444-4444-444444444444', '1.0.0', '55555555-5555-5555-5555-555555555555', 7)";

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0006_contract_test() {
    contract(
        6,
        &[
            &exists("mp_review.review"),
            &exists("mp_review.review_template"),
            "EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'mp_review.review'::regclass AND tgname = 'trg_review_no_self')",
            &policy("mp_review.review", "p_tenant_isolation"),
            &policy("mp_review.review_template", "p_shared_read"),
        ],
        &["to_regnamespace('mp_review') IS NULL"],
    );
    let e = rejected(&format!(
        "{VERSION_FIXTURE}; INSERT INTO mp_review.review (tenant_id, version_id, stage, decided_by, due_at)
           VALUES ('11111111-1111-1111-1111-111111111111', '66666666-6666-6666-6666-666666666666', 'tenant', 7, now())"
    ));
    assert!(
        e.contains("decided_by must differ"),
        "trg_review_no_self: {e}"
    );
    exec(&format!(
        "BEGIN; {VERSION_FIXTURE}; INSERT INTO mp_review.review (tenant_id, version_id, stage, decided_by, due_at)
           VALUES ('11111111-1111-1111-1111-111111111111', '66666666-6666-6666-6666-666666666666', 'tenant', 8, now()); ROLLBACK"
    ));
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0007_contract_test() {
    contract(
        7,
        &[
            "(SELECT seqstart FROM pg_sequence WHERE seqrelid = 'mp_release.version_code_seq'::regclass) = 1000",
            &exists("mp_release.release"),
            &exists("mp_release.ux_release_slot"),
            &exists("mp_release.miniapp_host_binding"),
            "(SELECT relkind FROM pg_class WHERE oid = 'mp_release.release_event'::regclass) = 'p'",
            &partitions("mp_release.release_event", 3),
            "(SELECT array_agg(a.attname::text ORDER BY a.attname) FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY (i.indkey) WHERE i.indrelid = 'mp_release.release_event'::regclass AND i.indisprimary) = '{created_at,id}'",
            &policy("mp_release.release_event", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_release') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0008_contract_test() {
    contract(
        8,
        &[
            &exists("mp_dist.host_session"),
            &exists("mp_dist.login_code"),
            &exists("mp_dist.manifest_token"),
            &exists("mp_dist.launch_ticket"),
            &exists("mp_dist.sdk_event_inbox"),
            &policy("mp_dist.manifest_token", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_dist') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0009_contract_test() {
    contract(
        9,
        &[
            &partitions("mp_auth.access_token", 8),
            &partitions("mp_auth.device_session", 8),
            "(SELECT array_agg(a.attname::text ORDER BY a.attname) FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = ANY (i.indkey) WHERE i.indrelid = 'mp_auth.access_token'::regclass AND i.indisprimary) = '{created_at,token_hash}'",
            &exists("mp_auth.ix_access_token_token"),
            &exists("mp_auth.ix_device_session_token"),
            "EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'ck_code_ttl' AND conrelid = 'mp_auth.authorization_code'::regclass)",
            &exists("mp_auth.mp_user"),
            &exists("mp_auth.openid_mapping"),
            &exists("mp_auth.oauth_client"),
            &exists("mp_auth.refresh_token"),
            &exists("mp_auth.revocation_job"),
            &policy("mp_auth.openid_mapping", "p_tenant_isolation"),
            &policy("mp_auth.refresh_token", "p_tenant_isolation"),
            &policy("mp_auth.device_session", "p_tenant_isolation"),
            "NOT (SELECT relrowsecurity FROM pg_class WHERE oid = 'mp_auth.scope_catalog'::regclass)",
        ],
        &["to_regnamespace('mp_auth') IS NULL"],
    );
    let e = rejected(
        "INSERT INTO mp_auth.authorization_code (code_hash, tenant_id, user_id, client_id, device_key_id, scopes, code_challenge, expires_at)
           VALUES (decode(repeat('ab', 32), 'hex'), gen_random_uuid(), gen_random_uuid(), 'c', gen_random_uuid(), '{}', repeat('a', 43), now() + interval '61 seconds')",
    );
    assert!(e.contains("ck_code_ttl"), "{e}");
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0010_contract_test() {
    contract(
        10,
        &[
            &exists("mp_search.search_outbox"),
            &exists("mp_search.generation_seq"),
            &exists("mp_search.index_state"),
            &policy("mp_search.search_outbox", "p_tenant_isolation"),
            "has_table_privilege('mp_miniapp_app', 'mp_search.search_outbox', 'INSERT')",
        ],
        &["to_regnamespace('mp_search') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0011_contract_test() {
    contract(
        11,
        &[
            &partitions("mp_analytics.analytics_outbox", 3),
            "(SELECT pg_get_indexdef('mp_analytics.ux_analytics_dedup'::regclass)) LIKE '%UNIQUE%(dedup_key, created_at)%'",
            &exists("mp_analytics.backend_state"),
            &exists("mp_analytics.daily_snapshot"),
            &policy("mp_analytics.analytics_outbox", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_analytics') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0012_contract_test() {
    contract(
        12,
        &[
            &partitions("mp_audit.audit_log", 3),
            &exists("mp_audit.approval"),
            "EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'ck_two_person')",
            &policy("mp_audit.audit_log", "p_tenant_isolation"),
            "NOT has_table_privilege('mp_audit_app', 'mp_audit.audit_log', 'UPDATE')",
            "has_table_privilege('mp_release_app', 'mp_audit.audit_log', 'INSERT')",
        ],
        &["to_regnamespace('mp_audit') IS NULL"],
    );
    let e = rejected(
        "INSERT INTO mp_audit.approval (tenant_id, action, resource_ref, payload, requested_by, approved_by, expires_at)
           VALUES (gen_random_uuid(), 'a', 'r', '{}', 1, 1, now())",
    );
    assert!(e.contains("ck_two_person"), "{e}");
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0013_contract_test() {
    contract(
        13,
        &[
            &partitions("mp_notify.webhook_delivery", 3),
            "EXISTS (SELECT 1 FROM pg_constraint WHERE conrelid = 'mp_notify.webhook_delivery'::regclass AND contype = 'u' AND pg_get_constraintdef(oid) = 'UNIQUE (event_id, created_at)')",
            &exists("mp_notify.inbox_item"),
            &exists("mp_notify.mail_template"),
            &exists("mp_notify.mail_queue"),
            &policy("mp_notify.mail_template", "p_shared_read"),
            "NOT (SELECT relrowsecurity FROM pg_class WHERE oid = 'mp_notify.mail_queue'::regclass)",
        ],
        &["to_regnamespace('mp_notify') IS NULL"],
    );
}

#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0014_contract_test() {
    contract(
        14,
        &[
            &exists("mp_file.store_kv"),
            &exists("mp_file.file_quota_usage"),
            &exists("mp_file.upload_session"),
            &policy("mp_file.store_kv", "p_tenant_isolation"),
        ],
        &["to_regnamespace('mp_file') IS NULL"],
    );
}

/// The dedup ledger follows tenant RLS and only the trigger claims keys for other app domains.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0021_contract_test() {
    contract(
        21,
        &[
            &exists("mp_analytics.analytics_outbox_key"),
            &policy("mp_analytics.analytics_outbox_key", "p_tenant_isolation"),
            &policy("mp_analytics.analytics_outbox_key", "p_worker_all"),
            "EXISTS (SELECT 1 FROM pg_trigger WHERE tgrelid = 'mp_analytics.analytics_outbox'::regclass AND tgname = 'claim_analytics_outbox_key')",
            "NOT has_table_privilege('mp_dist_app', 'mp_analytics.analytics_outbox_key', 'SELECT,INSERT')",
            "NOT has_function_privilege('mp_dist_app', 'mp_analytics.claim_analytics_outbox_key()', 'EXECUTE')",
        ],
        &[
            "to_regclass('mp_analytics.analytics_outbox_key') IS NULL",
            "to_regprocedure('mp_analytics.claim_analytics_outbox_key()') IS NULL",
            &exists("mp_analytics.analytics_outbox"),
        ],
    );
}

/// Analytics retention reads only tenant limits through the worker's narrow routine.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0022_contract_test() {
    contract(22, &[
        "to_regprocedure('mp_analytics.retention_plans(uuid[])') IS NOT NULL",
        "has_function_privilege('mp_analytics_worker', 'mp_analytics.retention_plans(uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_analytics_app', 'mp_analytics.retention_plans(uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_dist_app', 'mp_analytics.retention_plans(uuid[])', 'EXECUTE')",
        "NOT has_table_privilege('mp_analytics_worker', 'mp_saas.tenant_plan', 'SELECT')",
    ], &["to_regprocedure('mp_analytics.retention_plans(uuid[])') IS NULL"]);
}

/// Projection routines expose a bounded read to the search worker's role only.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0023_contract_test() {
    contract(23, &[
        "(SELECT count(*) = 3 AND bool_and(prosecdef) AND bool_and(proconfig @> ARRAY['search_path=pg_catalog']) FROM pg_proc WHERE oid IN (to_regprocedure('mp_search.read_miniapps(uuid[],uuid[])'), to_regprocedure('mp_search.read_versions(uuid[],uuid[])'), to_regprocedure('mp_search.read_orgs(uuid[],uuid[])')))",
        "has_function_privilege('mp_search_worker', 'mp_search.read_miniapps(uuid[],uuid[])', 'EXECUTE')",
        "has_function_privilege('mp_search_worker', 'mp_search.read_versions(uuid[],uuid[])', 'EXECUTE')",
        "has_function_privilege('mp_search_worker', 'mp_search.read_orgs(uuid[],uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_search_worker', 'mp_search.projection_keys(uuid[],uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_search_app', 'mp_search.read_miniapps(uuid[],uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_dist_app', 'mp_search.read_versions(uuid[],uuid[])', 'EXECUTE')",
        "NOT has_function_privilege('mp_search_readonly', 'mp_search.read_orgs(uuid[],uuid[])', 'EXECUTE')",
        "NOT has_table_privilege('mp_search_worker', 'mp_miniapp.miniapp', 'SELECT')",
        "NOT has_table_privilege('mp_search_worker', 'mp_miniapp.miniapp_version', 'SELECT')",
        "NOT has_table_privilege('mp_search_worker', 'mp_developer.developer_org', 'SELECT')",
    ], &[
        "to_regprocedure('mp_search.read_miniapps(uuid[],uuid[])') IS NULL",
        "to_regprocedure('mp_search.read_versions(uuid[],uuid[])') IS NULL",
        "to_regprocedure('mp_search.read_orgs(uuid[],uuid[])') IS NULL",
        "to_regprocedure('mp_search.projection_keys(uuid[],uuid[])') IS NULL",
    ]);
}

/// The rebuild scan only exposes bounded document keys to the search worker.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0024_contract_test() {
    contract(24, &[
        "(SELECT prosecdef AND provolatile = 's' AND proconfig @> ARRAY['search_path=pg_catalog']
          FROM pg_proc WHERE oid = to_regprocedure('mp_search.scan_rebuild_keys(uuid,text,uuid,integer)'))",
        "has_function_privilege('mp_search_worker', 'mp_search.scan_rebuild_keys(uuid,text,uuid,integer)', 'EXECUTE')",
        "NOT has_function_privilege('mp_search_app', 'mp_search.scan_rebuild_keys(uuid,text,uuid,integer)', 'EXECUTE')",
        "NOT has_function_privilege('mp_search_readonly', 'mp_search.scan_rebuild_keys(uuid,text,uuid,integer)', 'EXECUTE')",
        "NOT has_function_privilege('mp_dist_worker', 'mp_search.scan_rebuild_keys(uuid,text,uuid,integer)', 'EXECUTE')",
        "NOT has_table_privilege('mp_search_worker', 'mp_miniapp.miniapp', 'SELECT')",
        "NOT has_table_privilege('mp_search_worker', 'mp_miniapp.miniapp_version', 'SELECT')",
        "NOT has_table_privilege('mp_search_worker', 'mp_developer.developer_org', 'SELECT')",
    ], &[
        "to_regprocedure('mp_search.scan_rebuild_keys(uuid,text,uuid,integer)') IS NULL",
        "to_regprocedure('mp_search.read_miniapps(uuid[],uuid[])') IS NOT NULL",
    ]);
    let unsupported = rejected(
        "SELECT * FROM mp_search.scan_rebuild_keys(
          '10000000-0000-0000-0000-000000000001', 'outbox', NULL, 500)",
    );
    assert!(
        unsupported.contains("unsupported search rebuild index"),
        "{unsupported}"
    );
}

/// Publication can recover an external alias change and keeps retirement rows tenant scoped.
#[test]
#[ignore = "slow: needs the throwaway PG of scripts/migrate/test-env.sh"]
fn migration_0025_contract_test() {
    contract(
        25,
        &[
            &exists("mp_search.retired_index"),
            &exists("mp_search.ix_retired_search_index_due"),
            &policy("mp_search.retired_index", "p_tenant_isolation"),
            &policy("mp_search.retired_index", "p_worker_all"),
            "has_table_privilege('mp_search_worker', 'mp_search.retired_index', 'DELETE')",
            "NOT has_table_privilege('mp_dist_worker', 'mp_search.retired_index', 'DELETE')",
            "EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'mp_search.index_state'::regclass AND attname = 'applied_generation' AND attnotnull AND NOT attisdropped)",
            "EXISTS (SELECT FROM pg_constraint WHERE conrelid = 'mp_search.index_state'::regclass AND conname = 'search_rebuild_switch_complete')",
        ],
        &[
            "to_regclass('mp_search.retired_index') IS NULL",
            "NOT EXISTS (SELECT FROM pg_attribute WHERE attrelid = 'mp_search.index_state'::regclass AND attname = 'applied_generation' AND NOT attisdropped)",
        ],
    );
    let invalid = rejected(
        "INSERT INTO mp_search.index_state (tenant_id, index, switch_generation)
         VALUES ('10000000-0000-0000-0000-000000000001', 'orgs', 1)",
    );
    assert!(
        invalid.contains("search_rebuild_switch_complete"),
        "{invalid}"
    );
}
