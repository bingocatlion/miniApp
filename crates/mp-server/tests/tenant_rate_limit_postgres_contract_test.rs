#![cfg(feature = "diesel-backend")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::sql_types::{Integer, Text, Uuid as SqlUuid};
use diesel::{sql_query, RunQueryDsl};
use uuid::Uuid;

#[derive(diesel::QueryableByName)]
struct QuotaRow {
    #[diesel(sql_type = Integer)]
    rpm: i32,
}

#[derive(diesel::QueryableByName)]
struct BoolRow {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    allowed: bool,
}

#[test]
fn should_expose_only_tenant_plan_rpm_to_application_roles() {
    // given: tenants with no plan and a custom plan are stored in PostgreSQL
    let pool = pg_test_db::fresh_pool_with_setup("tenant_rate_limit", 1, "");
    let mut connection = pool.get().expect("get PostgreSQL connection");
    let basic_tenant = Uuid::new_v4();
    let custom_tenant = Uuid::new_v4();
    let plan_id = Uuid::new_v4();
    sql_query("INSERT INTO mp_saas.tenant_plan (id, name, rate_limit_rpm) VALUES ($1, 'custom-rate-test', 3000)")
        .bind::<SqlUuid, _>(plan_id)
        .execute(&mut connection)
        .expect("insert custom tenant plan");
    for (id, domain, plan) in [
        (basic_tenant, "basic-rate-test.example", None),
        (custom_tenant, "custom-rate-test.example", Some(plan_id)),
    ] {
        sql_query("INSERT INTO public.tenants (id, name, domain, plan_id) VALUES ($1, $2, $2, $3)")
            .bind::<SqlUuid, _>(id)
            .bind::<Text, _>(domain)
            .bind::<diesel::sql_types::Nullable<SqlUuid>, _>(plan)
            .execute(&mut connection)
            .expect("insert tenant for RPM lookup");
    }

    // when: inspect table privileges as the migration owner, then invoke the lookup as an app role
    let cannot_read_plan_table = sql_query(
        "SELECT NOT has_table_privilege('mp_identity_app', 'mp_saas.tenant_plan', 'SELECT') AS allowed",
    )
    .get_result::<BoolRow>(&mut connection)
    .expect("verify plan table stays private");
    sql_query("SET ROLE mp_identity_app")
        .execute(&mut connection)
        .expect("switch to application role");
    let basic = sql_query("SELECT mp_platform.tenant_rate_limit_rpm($1) AS rpm")
        .bind::<SqlUuid, _>(basic_tenant)
        .get_result::<QuotaRow>(&mut connection)
        .expect("read basic plan RPM");
    let custom = sql_query("SELECT mp_platform.tenant_rate_limit_rpm($1) AS rpm")
        .bind::<SqlUuid, _>(custom_tenant)
        .get_result::<QuotaRow>(&mut connection)
        .expect("read custom plan RPM");
    sql_query("RESET ROLE")
        .execute(&mut connection)
        .expect("reset application role");

    // then: basic defaults to 600, custom RPM is honored, and plan table access stays denied
    assert_eq!(basic.rpm, 600);
    assert_eq!(custom.rpm, 3000);
    assert!(cannot_read_plan_table.allowed);
}
