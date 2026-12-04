//! Review decisions tested against the deployed PostgreSQL schema and RLS roles.
#![cfg(feature = "miniapp-distribution")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{Jsonb, Uuid as SqlUuid},
};
use mp_server::{
    errors::ErrorCode,
    repository::diesel_impl::{
        review_decision::{prepare_in, PreparedDecision, ReviewDecisionError, ReviewVerdict},
        TenantTx,
    },
};
use serde_json::{json, Value};
use uuid::Uuid;

const SUBMITTER: i64 = 81;
const REVIEWER: i64 = 82;

struct ReviewFixture {
    db: PgConnection,
    writer: PgConnection,
    tenant: Uuid,
    foreign: Uuid,
    app: Uuid,
    version: Uuid,
    review: Uuid,
    platform_review: Uuid,
}

impl ReviewFixture {
    /// Seeds the same rows as submission and claim, with a restricted transaction login.
    fn new() -> Self {
        let url = pg_test_db::fresh_database_url("tenant_review_decision");
        let mut db = PgConnection::establish(&url).unwrap();
        let [tenant, foreign, org, app, package, version, review, platform_review] =
            std::array::from_fn(|_| Uuid::now_v7());
        let role = format!("tenant_review_{}", Uuid::new_v4().simple());
        db.batch_execute(&format!(
            "CREATE ROLE {role} LOGIN NOSUPERUSER NOBYPASSRLS;
             GRANT mp_review_app, mp_miniapp_app TO {role};
             INSERT INTO public.tenants (id,name,domain) VALUES
               ('{tenant}','Review','review.fixture.test'), ('{foreign}','Other','other-review.fixture.test');
             INSERT INTO public.users (id,tenant_id,username,email,password_hash) VALUES
               ({SUBMITTER},'{tenant}','submitter','submitter@fixture.test','fixture'),
               ({REVIEWER},'{tenant}','reviewer','reviewer@fixture.test','fixture');
             INSERT INTO mp_developer.developer_org (id,tenant_id,org_ref,name,owner_user_id,state)
               VALUES ('{org}','{tenant}','org_review','Review Org',{SUBMITTER},'active');
             INSERT INTO mp_miniapp.miniapp (id,tenant_id,org_id,app_id,name)
               VALUES ('{app}','{tenant}','{org}','mp_app_review_fixture','Review App');
             INSERT INTO mp_miniapp.package_artifact
               (id,tenant_id,miniapp_id,storage_key,sha256,size_bytes,main_size_bytes,file_count,app_config,pages,uploaded_by)
               VALUES ('{package}','{tenant}','{app}','fixture/package',decode(repeat('00',32),'hex'),
                       1,1,1,'{{}}',ARRAY['index'],{SUBMITTER});
             INSERT INTO mp_miniapp.miniapp_version (id,tenant_id,miniapp_id,version_name,package_id,state,submitted_by,revision)
               VALUES ('{version}','{tenant}','{app}','1.0.0','{package}','tenant_review',{SUBMITTER},7);
             INSERT INTO mp_review.review
               (id,tenant_id,version_id,stage,state,claimed_by,claimed_at,checklist,due_at,revision)
               VALUES ('{review}','{tenant}','{version}','tenant','claimed',{REVIEWER},now(),
                       '{{\"__mode\":\"tenant_only\",\"items\":[{{\"key\":\"privacy_policy\",\"required\":true,\"kind\":\"bool\",\"value\":null}}]}}',
                       now()+interval '1 day',4),
                      ('{platform_review}','{tenant}','{version}','platform','claimed',{REVIEWER},now(),
                       '{{}}',now()+interval '1 day',4);"
        )).unwrap();
        let mut writer_url = reqwest::Url::parse(&url).unwrap();
        writer_url.set_username(&role).unwrap();
        writer_url.set_password(None).unwrap();
        let writer = PgConnection::establish(writer_url.as_str()).unwrap();
        Self {
            db,
            writer,
            tenant,
            foreign,
            app,
            version,
            review,
            platform_review,
        }
    }

    /// Reads the full persisted rows to catch changes to state, revisions and timestamps.
    fn snapshot(&mut self) -> Value {
        #[derive(QueryableByName)]
        struct Snapshot {
            #[diesel(sql_type = Jsonb)]
            value: Value,
        }
        diesel::sql_query(
            "SELECT jsonb_build_array(to_jsonb(r),to_jsonb(v),to_jsonb(a)) AS value
               FROM mp_review.review r JOIN mp_miniapp.miniapp_version v ON v.id=r.version_id
               JOIN mp_miniapp.miniapp a ON a.id=v.miniapp_id
              WHERE r.id=$1 AND v.id=$2 AND a.id=$3",
        )
        .bind::<SqlUuid, _>(self.review)
        .bind::<SqlUuid, _>(self.version)
        .bind::<SqlUuid, _>(self.app)
        .get_result::<Snapshot>(&mut self.db)
        .unwrap()
        .value
    }

    /// Runs each attempted decision through the real tenant transaction boundary.
    fn prepare(
        &mut self,
        tenant: Uuid,
        actor: i64,
        review: Uuid,
        body: Value,
    ) -> Result<PreparedDecision, ReviewDecisionError> {
        TenantTx::run_with(&mut self.writer, tenant, |conn| {
            prepare_in(conn, tenant, actor, review, &body)
        })
    }
}

/// Exercises rejected transitions and confirms template answers do not alter persisted review data.
#[test]
fn should_gate_review_decisions_before_any_write() {
    let mut fixture = ReviewFixture::new();
    let ReviewFixture {
        tenant,
        foreign,
        review,
        platform_review,
        ..
    } = fixture;
    let before = fixture.snapshot();
    let approved =
        json!({"decision":"approve","checklist":{"privacy_policy":true},"expected_revision":4});
    for (scope, actor, target, request, code, revision) in [
        (
            foreign,
            REVIEWER,
            review,
            approved.clone(),
            ErrorCode::ResourceNotFound,
            None,
        ),
        (
            tenant,
            REVIEWER,
            platform_review,
            approved.clone(),
            ErrorCode::ResourceNotFound,
            None,
        ),
        (
            tenant,
            83,
            review,
            approved.clone(),
            ErrorCode::ReviewNotClaimed,
            None,
        ),
        (
            tenant,
            REVIEWER,
            review,
            json!({"decision":"approve","checklist":{},"expected_revision":3}),
            ErrorCode::RevisionConflict,
            Some(4),
        ),
        (
            tenant,
            REVIEWER,
            review,
            json!({"decision":"approve","checklist":{},"expected_revision":4}),
            ErrorCode::InvalidParams,
            None,
        ),
        (
            tenant,
            REVIEWER,
            review,
            json!({"decision":"reject","reason":"一二三四五六七八九","checklist":{"privacy_policy":true},"expected_revision":4}),
            ErrorCode::InvalidParams,
            None,
        ),
        (
            tenant,
            REVIEWER,
            review,
            json!({"decision":"approve","checklist":{"privacy_policy":"yes"},"expected_revision":4}),
            ErrorCode::InvalidParams,
            None,
        ),
        (
            tenant,
            REVIEWER,
            review,
            json!({"decision":"approve","checklist":{"privacy_policy":false,"__mode":"tenant_only"},"expected_revision":4}),
            ErrorCode::InvalidParams,
            None,
        ),
    ] {
        let Err(ReviewDecisionError::Rejected(error)) =
            fixture.prepare(scope, actor, target, request)
        else {
            panic!("expected {code:?} rejection");
        };
        assert_eq!(error.code, code);
        assert_eq!(
            error
                .details
                .as_ref()
                .and_then(|d| d["current_revision"].as_i64()),
            revision
        );
        assert_eq!(fixture.snapshot(), before);
    }

    fixture
        .db
        .batch_execute(&format!(
            "UPDATE mp_review.review SET tenant_id='{foreign}' WHERE id='{review}'"
        ))
        .unwrap();
    let inconsistent_scope = fixture.snapshot();
    let Err(ReviewDecisionError::Rejected(error)) =
        fixture.prepare(foreign, REVIEWER, review, approved.clone())
    else {
        panic!("expected cross-tenant version rejection");
    };
    assert_eq!(error.code, ErrorCode::ResourceNotFound);
    assert!(error.details.is_none());
    assert_eq!(fixture.snapshot(), inconsistent_scope);

    fixture.db.batch_execute(&format!(
        "UPDATE mp_review.review SET tenant_id='{tenant}', claimed_by={SUBMITTER} WHERE id='{review}'"
    )).unwrap();
    let self_claimed = fixture.snapshot();
    let Err(ReviewDecisionError::Rejected(error)) =
        fixture.prepare(tenant, SUBMITTER, review, approved)
    else {
        panic!("expected self-review rejection");
    };
    assert_eq!(error.code, ErrorCode::ReviewerConflict);
    assert_eq!(fixture.snapshot(), self_claimed);

    fixture
        .db
        .batch_execute(&format!(
            "UPDATE mp_review.review SET claimed_by={REVIEWER} WHERE id='{review}'"
        ))
        .unwrap();
    let before_reject = fixture.snapshot();
    let request = json!({"decision":"reject","reason":"  一二三四五六七八九十  ","checklist":{"privacy_policy":false},"expected_revision":4});
    let prepared = fixture.prepare(tenant, REVIEWER, review, request).unwrap();
    assert_eq!(prepared.verdict, ReviewVerdict::Reject);
    assert_eq!(prepared.reason.as_deref(), Some("一二三四五六七八九十"));
    assert_eq!(prepared.checklist["__mode"], "tenant_only");
    assert_eq!(prepared.checklist["items"][0]["value"], false);
    assert_eq!(fixture.snapshot(), before_reject);
}
