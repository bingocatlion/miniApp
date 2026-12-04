//! Review decisions tested against the deployed PostgreSQL schema and RLS roles.
#![cfg(feature = "miniapp-distribution")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{
    connection::SimpleConnection,
    prelude::*,
    sql_types::{BigInt, Jsonb, Uuid as SqlUuid},
};
use mp_server::{
    errors::ErrorCode,
    repository::diesel_impl::{
        review_decision::{
            decide_in, prepare_in, DecisionResult, PreparedDecision, ReviewDecisionError,
            ReviewVerdict,
        },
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
    writer_url: String,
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
            writer_url: writer_url.into(),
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

#[derive(QueryableByName, Debug, PartialEq, Eq)]
struct Effects {
    #[diesel(sql_type = BigInt)]
    audit: i64,
    #[diesel(sql_type = BigInt)]
    search: i64,
    #[diesel(sql_type = BigInt)]
    analytics: i64,
    #[diesel(sql_type = BigInt)]
    webhook: i64,
    #[diesel(sql_type = BigInt)]
    inbox: i64,
    #[diesel(sql_type = BigInt)]
    mail: i64,
}

impl ReviewFixture {
    /// Counts the durable rows produced by this tenant's decision.
    fn effects(&mut self) -> Effects {
        diesel::sql_query(
            "SELECT (SELECT count(*) FROM mp_audit.audit_log WHERE tenant_id=$1 AND action='tenant.reviews.decide') AS audit,
                    (SELECT count(*) FROM mp_search.search_outbox WHERE tenant_id=$1 AND doc_id=$2::uuid::text AND index='versions') AS search,
                    (SELECT count(*) FROM mp_analytics.analytics_outbox WHERE tenant_id=$1 AND event='ReviewDecided') AS analytics,
                    (SELECT count(*) FROM mp_notify.webhook_delivery WHERE tenant_id=$1 AND event='review.decided') AS webhook,
                    (SELECT count(*) FROM mp_notify.inbox_item WHERE tenant_id=$1 AND kind='review.decided') AS inbox,
                    (SELECT count(*) FROM mp_notify.mail_queue WHERE tenant_id=$1 AND template='review.decided') AS mail",
        )
        .bind::<SqlUuid,_>(self.tenant)
        .bind::<SqlUuid,_>(self.version)
        .get_result(&mut self.db)
        .unwrap()
    }

    /// Adds real notification recipients and subscribed production and sandbox clients.
    fn seed_decision_subscribers(&mut self) {
        let tenant = self.tenant;
        let app = self.app;
        self.db.batch_execute(&format!(
            "DELETE FROM mp_review.review WHERE id='{}';
             INSERT INTO public.users (id,tenant_id,username,email,password_hash)
               VALUES (83,'{tenant}','org-admin','org-admin@fixture.test','fixture');
             INSERT INTO mp_developer.developer_member (org_id,user_id,role)
               SELECT org_id,83,'admin' FROM mp_miniapp.miniapp WHERE id='{app}';
             INSERT INTO mp_auth.oauth_client (tenant_id,miniapp_id,environment,client_id,webhook_url,webhook_events)
               VALUES ('{tenant}','{app}','production','review-prod','https://prod.fixture.invalid',ARRAY['review.decided']),
                      ('{tenant}','{app}','sandbox','review-sandbox','https://sandbox.fixture.invalid',ARRAY['review.decided']);",
            self.platform_review
        )).unwrap();
    }
}

/// Runs a decision on the non-owner connection and returns the committed outcome.
fn decide(
    conn: &mut PgConnection,
    tenant: Uuid,
    review: Uuid,
    body: &Value,
) -> Result<DecisionResult, ReviewDecisionError> {
    TenantTx::run_with(conn, tenant, |conn| {
        decide_in(conn, tenant, REVIEWER, review, Uuid::now_v7(), body)
    })
}

/// Forces a real search outbox write failure, then races two retries against the same revision.
#[test]
fn should_commit_one_review_decision_with_all_effects_after_rollback() {
    let mut fixture = ReviewFixture::new();
    fixture.seed_decision_subscribers();
    let ReviewFixture {
        tenant,
        review,
        version,
        ..
    } = fixture;
    let body =
        json!({"decision":"approve","checklist":{"privacy_policy":true},"expected_revision":4});
    let before = fixture.snapshot();
    let before_effects = fixture.effects();
    fixture
        .db
        .batch_execute(&format!(
            "ALTER TABLE mp_search.search_outbox ADD CONSTRAINT deny_review_search
         CHECK (doc_id <> '{version}') NOT VALID"
        ))
        .unwrap();
    let failed = decide(&mut fixture.writer, tenant, review, &body);
    assert!(matches!(failed, Err(ReviewDecisionError::Database(error))
        if error.to_string().contains("deny_review_search")));
    assert_eq!(fixture.snapshot(), before);
    assert_eq!(fixture.effects(), before_effects);
    fixture
        .db
        .batch_execute("ALTER TABLE mp_search.search_outbox DROP CONSTRAINT deny_review_search")
        .unwrap();

    let start = std::sync::Barrier::new(2);
    let outcomes = std::thread::scope(|scope| {
        [0, 1]
            .map(|_| {
                let mut conn = PgConnection::establish(&fixture.writer_url).unwrap();
                let start = &start;
                let body = &body;
                scope.spawn(move || {
                    start.wait();
                    decide(&mut conn, tenant, review, body)
                })
            })
            .map(|thread| thread.join().unwrap())
    });
    let mut successful = 0;
    let mut stale = 0;
    for outcome in outcomes {
        match outcome {
            Ok(result) => {
                assert_eq!(result.review_state, "approved");
                assert_eq!(result.version_state, "approved");
                assert_eq!(result.revision, 5);
                assert!(result.platform_review_id.is_none());
                successful += 1;
            }
            Err(ReviewDecisionError::Rejected(error)) => {
                assert_eq!(error.code, ErrorCode::RevisionConflict);
                assert_eq!(error.details.unwrap()["current_revision"], 5);
                stale += 1;
            }
            Err(error) => panic!("unexpected commit result {error:?}"),
        }
    }
    assert_eq!((successful, stale), (1, 1));
    let after = fixture.snapshot();
    assert_eq!(after[0]["revision"], 5);
    assert_eq!(after[0]["decided_by"], REVIEWER);
    assert_eq!(after[0]["checklist"]["items"][0]["value"], true);
    assert_eq!(after[1]["revision"], 8);
    assert!(after[1]["approved_at"].is_string());
    assert_eq!(after[2], before[2]);
    assert_eq!(
        fixture.effects(),
        Effects {
            audit: 1,
            search: 1,
            analytics: 1,
            webhook: 2,
            inbox: 2,
            mail: 2
        }
    );
}

/// A rejected version stays rejected even when the subscription plan samples every approval.
#[test]
fn should_reject_without_platform_review_when_reason_and_checklist_are_valid() {
    let mut fixture = ReviewFixture::new();
    fixture.seed_decision_subscribers();
    let ReviewFixture { tenant, review, .. } = fixture;
    fixture.db.batch_execute(&format!(
        "UPDATE mp_review.review SET checklist=jsonb_set(checklist,'{{__mode}}','\"tenant_then_platform\"')
          WHERE id='{review}';
         INSERT INTO mp_saas.tenant_plan (id,name,is_default,platform_sample_ratio)
              VALUES (gen_random_uuid(),'Review Contract',false,100);
         UPDATE public.tenants SET plan_id=(SELECT id FROM mp_saas.tenant_plan WHERE name='Review Contract')
          WHERE id='{tenant}';
         UPDATE mp_auth.oauth_client SET webhook_events=ARRAY['ping'] WHERE client_id='review-sandbox';"
    )).unwrap();
    let body = json!({
        "decision":"reject","checklist":{"privacy_policy":false},"expected_revision":4,
        "reason":"缺少清晰的隐私政策说明",
    });
    let result = decide(&mut fixture.writer, tenant, review, &body).unwrap();
    assert_eq!(result.review_state, "rejected");
    assert_eq!(result.version_state, "rejected");
    assert!(result.platform_review_id.is_none());
    let persisted = fixture.snapshot();
    assert_eq!(persisted[0]["reason"], body["reason"]);
    assert_eq!(persisted[0]["checklist"]["items"][0]["value"], false);
    assert_eq!(persisted[1]["revision"], 8);
    assert!(persisted[1]["approved_at"].is_null());
    assert_eq!(
        fixture.effects(),
        Effects {
            audit: 1,
            search: 1,
            analytics: 1,
            webhook: 1,
            inbox: 2,
            mail: 2
        }
    );
}

/// A sampled approval creates the platform stage with its own template and configured SLA.
#[test]
fn should_enqueue_platform_review_when_approval_is_sampled() {
    let mut fixture = ReviewFixture::new();
    fixture.seed_decision_subscribers();
    let ReviewFixture {
        tenant,
        review,
        version,
        ..
    } = fixture;
    let template = Uuid::now_v7();
    fixture.db.batch_execute(&format!(
        "UPDATE mp_review.review SET checklist=jsonb_set(checklist,'{{__mode}}','\"tenant_then_platform\"')
          WHERE id='{review}';
         INSERT INTO mp_saas.tenant_plan (id,name,platform_sample_ratio)
               VALUES (gen_random_uuid(),'Review Contract',100);
         UPDATE public.tenants SET plan_id=(SELECT id FROM mp_saas.tenant_plan WHERE name='Review Contract')
          WHERE id='{tenant}';
         INSERT INTO mp_saas.tenant_settings (tenant_id,review_mode_override) VALUES ('{tenant}','tenant_only');
         INSERT INTO mp_platform.platform_settings (key,value) VALUES ('review_sla_hours','{{\"platform\":12}}');
         INSERT INTO mp_review.review_template (id,name,checklist,is_default)
            VALUES ('{template}','Platform','{{\"stage\":\"platform\",\"items\":[{{\"key\":\"platform_check\",\"required\":true,\"kind\":\"bool\",\"value\":true}}]}}',true);
         INSERT INTO public.tenants(id,name,domain)
            VALUES ('00000000-0000-0000-0000-000000000000','System','review-system.fixture.test')
            ON CONFLICT (id) DO NOTHING;
         INSERT INTO public.users(id,tenant_id,username,email,password_hash,account_kind)
            VALUES (84,'00000000-0000-0000-0000-000000000000','operator','operator@fixture.test','fixture','operator');
         INSERT INTO public.casbin_rule(ptype,v0,v1,v2) VALUES ('g','u:84','platform_reviewer','*');"
    )).unwrap();
    let body =
        json!({"decision":"approve","checklist":{"privacy_policy":true},"expected_revision":4});
    let result = decide(&mut fixture.writer, tenant, review, &body).unwrap();
    let platform = result.platform_review_id.unwrap();
    assert_eq!(result.version_state, "platform_review");
    assert_eq!(result.review_state, "approved");
    assert!(fixture.snapshot()[1]["approved_at"].is_null());
    #[derive(QueryableByName)]
    struct SampledReview {
        #[diesel(sql_type = Jsonb)]
        checklist: Value,
        #[diesel(sql_type = BigInt)]
        notices: i64,
    }
    let row = diesel::sql_query(
        "SELECT checklist,
                (SELECT count(*) FROM mp_notify.inbox_item
                  WHERE tenant_id=$1 AND kind='review.submitted' AND surface='admin'
                    AND recipient_user_id=84 AND params->>'review_id'=$2::uuid::text) AS notices
           FROM mp_review.review WHERE tenant_id=$1 AND id=$2 AND version_id=$3
             AND stage='platform' AND state='pending' AND sampled
             AND due_at-created_at=interval '12 hours'",
    )
    .bind::<SqlUuid, _>(tenant)
    .bind::<SqlUuid, _>(platform)
    .bind::<SqlUuid, _>(version)
    .get_result::<SampledReview>(&mut fixture.db)
    .unwrap();
    assert_eq!(row.notices, 1);
    assert_eq!(row.checklist["template_id"], template.to_string());
    assert_eq!(row.checklist["items"][0]["key"], "platform_check");
    assert!(row.checklist["items"][0]["value"].is_null());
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
