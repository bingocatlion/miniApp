//! Mini-app metadata writes through the restricted PostgreSQL application role.
#![cfg(feature = "miniapp-distribution")]

#[path = "support/pg_test_db.rs"]
mod pg_test_db;

use diesel::{connection::SimpleConnection, prelude::*};
use mp_contract::generated::DevAppsUpdateRequest;
use mp_kernel::ids::PublicIdKind;
use mp_server::{
    errors::ErrorCode,
    repository::diesel_impl::{
        app_metadata::{prepare_icon_in, update_in, AppMetadataError},
        tenant_tx::TenantTx,
    },
};
use std::sync::Barrier;
use uuid::Uuid;

struct AppFixture {
    owner: PgConnection,
    runtime_url: reqwest::Url,
    tenant: Uuid,
    org: Uuid,
    app: Uuid,
    app_ref: String,
}

impl AppFixture {
    /// Seeds a revision-4 app and connects through an RLS-constrained service login.
    fn new() -> Self {
        let url = pg_test_db::fresh_database_url("dev_app_metadata");
        let mut owner = PgConnection::establish(&url).unwrap();
        let tenant = Uuid::now_v7();
        let org = Uuid::now_v7();
        let app = Uuid::now_v7();
        let app_ref = PublicIdKind::MiniApp.encode(app.as_u128());
        let login = format!("app_metadata_{}", Uuid::new_v4().simple());
        owner
            .batch_execute(&format!(
                "CREATE ROLE {login} LOGIN NOSUPERUSER NOBYPASSRLS;
                 GRANT mp_miniapp_app TO {login};
                 INSERT INTO public.tenants (id, name, domain)
                       VALUES ('{tenant}', 'Metadata', 'metadata.fixture.test');
                 INSERT INTO public.users (id, tenant_id, username, email, password_hash)
                       VALUES (901, '{tenant}', 'editor', 'editor@fixture.test', 'fixture'),
                              (902, '{tenant}', 'admin', 'admin@fixture.test', 'fixture'),
                              (903, '{tenant}', 'viewer', 'viewer@fixture.test', 'fixture');
                 INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
                       VALUES ('{org}', '{tenant}', 'metadata-org', 'Organization', 901, 'active');
                 INSERT INTO mp_developer.developer_member (org_id, user_id, role)
                       VALUES ('{org}', 901, 'editor'), ('{org}', 902, 'admin'),
                              ('{org}', 903, 'viewer');
                 INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, app_alias, name, revision)
                       VALUES ('{app}', '{tenant}', '{org}', '{app_ref}', 'metadata-app', 'Original', 4);"
            ))
            .unwrap();
        let mut runtime_url = reqwest::Url::parse(&url).unwrap();
        runtime_url.set_username(&login).unwrap();
        runtime_url.set_password(None).unwrap();
        Self {
            owner,
            runtime_url,
            tenant,
            org,
            app,
            app_ref,
        }
    }

    /// Opens a new service connection for each independent transaction.
    fn runtime(&self) -> PgConnection {
        PgConnection::establish(self.runtime_url.as_str()).unwrap()
    }
}

/// Builds a metadata patch that leaves untouched fields omitted.
fn rename(revision: i64, name: &str) -> DevAppsUpdateRequest {
    DevAppsUpdateRequest {
        expected_revision: revision,
        name: Some(name.into()),
        description: None,
        category: None,
        icon_file_id: None,
    }
}

/// An authorized stale write exposes the current revision and changes no row.
#[test]
fn should_report_current_revision_when_editor_submits_stale_metadata() {
    let mut fixture = AppFixture::new();
    let tenant = fixture.tenant;
    let result = TenantTx::run_with(&mut fixture.runtime(), tenant, |conn| {
        update_in(
            conn,
            tenant,
            901,
            &fixture.app_ref,
            &rename(3, "Stale"),
            None,
        )
    });
    let Err(AppMetadataError::Rejected(error)) = result else {
        panic!("expected revision rejection, got {result:?}");
    };
    assert_eq!(error.code, ErrorCode::RevisionConflict);
    assert_eq!(error.details.unwrap()["current_revision"], 4);
    let unchanged = diesel::sql_query(
        "SELECT count(*) AS count FROM mp_miniapp.miniapp WHERE id = $1 AND name = 'Original' AND revision = 4",
    )
    .bind::<diesel::sql_types::Uuid, _>(fixture.app)
    .get_result::<Count>(&mut fixture.owner)
    .unwrap();
    assert_eq!(unchanged.count, 1);
}

/// Independent connections race on the same revision through both supported app references.
#[test]
fn should_commit_only_one_update_when_two_editors_race_at_the_same_revision() {
    let mut fixture = AppFixture::new();
    let start = Barrier::new(2);
    let tenant = fixture.tenant;
    let outcomes = std::thread::scope(|scope| {
        [
            (901, fixture.app_ref.as_str(), "First"),
            (902, "metadata-app", "Second"),
        ]
        .map(|(actor, app_ref, name)| {
            let mut conn = fixture.runtime();
            let start = &start;
            scope.spawn(move || {
                let request = rename(4, name);
                start.wait();
                TenantTx::run_with(&mut conn, tenant, |conn| {
                    update_in(conn, tenant, actor, app_ref, &request, None)
                })
            })
        })
        .map(|writer| writer.join().unwrap())
    });
    let mut committed = None;
    let mut conflicts = 0;
    for outcome in outcomes {
        match outcome {
            Ok(response) => {
                assert_eq!(response.app_id, fixture.app_ref);
                assert_eq!(response.revision, 5);
                assert!(committed.replace(response.name).is_none());
            }
            Err(AppMetadataError::Rejected(error)) => {
                assert_eq!(error.code, ErrorCode::RevisionConflict);
                assert_eq!(error.details.unwrap()["current_revision"], 5);
                conflicts += 1;
            }
            Err(error) => panic!("unexpected update result: {error:?}"),
        }
    }
    assert_eq!(conflicts, 1);
    let persisted = diesel::sql_query(
        "SELECT count(*) AS count FROM mp_miniapp.miniapp WHERE id = $1 AND name = $2 AND revision = 5",
    )
    .bind::<diesel::sql_types::Uuid, _>(fixture.app)
    .bind::<diesel::sql_types::Text, _>(committed.unwrap())
    .get_result::<Count>(&mut fixture.owner)
    .unwrap();
    assert_eq!(persisted.count, 1);
}

/// Membership and tenant checks precede revision disclosure.
#[test]
fn should_hide_revision_when_caller_is_outside_the_app_scope() {
    let mut fixture = AppFixture::new();
    let other_org = Uuid::now_v7();
    let other_app = Uuid::now_v7();
    let other_ref = PublicIdKind::MiniApp.encode(other_app.as_u128());
    let foreign_tenant = Uuid::now_v7();
    let tenant = fixture.tenant;
    fixture
        .owner
        .batch_execute(&format!(
        "INSERT INTO mp_developer.developer_org (id, tenant_id, org_ref, name, owner_user_id, state)
               VALUES ('{other_org}', '{tenant}', 'other-org', 'Other organization', 902, 'active');
         INSERT INTO mp_developer.developer_member (org_id, user_id, role)
               VALUES ('{other_org}', 902, 'owner');
         INSERT INTO mp_miniapp.miniapp (id, tenant_id, org_id, app_id, name, revision)
               VALUES ('{other_app}', '{tenant}', '{other_org}', '{other_ref}', 'Other program', 6);
         INSERT INTO public.tenants (id, name, domain)
               VALUES ('{foreign_tenant}', 'Foreign', 'foreign.fixture.test');"
    ))
        .unwrap();
    let mut conn = fixture.runtime();
    let request = rename(3, "Rejected");
    for (scope, actor, app_ref, code) in [
        (tenant, 901, other_ref.as_str(), ErrorCode::MiniAppNotFound),
        (
            foreign_tenant,
            901,
            fixture.app_ref.as_str(),
            ErrorCode::MiniAppNotFound,
        ),
        (
            tenant,
            903,
            fixture.app_ref.as_str(),
            ErrorCode::PermissionDenied,
        ),
    ] {
        let result = TenantTx::run_with(&mut conn, scope, |conn| {
            update_in(conn, scope, actor, app_ref, &request, None)
        });
        let Err(AppMetadataError::Rejected(error)) = result else {
            panic!("expected scope rejection, got {result:?}");
        };
        assert_eq!(error.code, code);
        assert!(error.details.is_none(), "revision must not be disclosed");
    }
    fixture
        .owner
        .batch_execute(&format!(
            "UPDATE mp_developer.developer_org SET state = 'suspended' WHERE id = '{}'",
            fixture.org,
        ))
        .unwrap();
    let result = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, &fixture.app_ref, &request, None)
    });
    let Err(AppMetadataError::Rejected(error)) = result else {
        panic!("expected suspended organization rejection, got {result:?}");
    };
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert!(error.details.is_none());
}

/// Uses bytes that exercise the actual PNG dimensions parser in the metadata validator.
fn png(width: u32, height: u32) -> Vec<u8> {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(
            &vec![0; (width * height) as usize],
            width,
            height,
            image::ExtendedColorType::L8,
        )
        .unwrap();
    bytes
}

/// Duplicate names, invalid categories and unusable icons never consume a revision.
#[test]
fn should_apply_metadata_only_when_name_category_and_icon_pass_validation() {
    let mut fixture = AppFixture::new();
    let tenant = fixture.tenant;
    let org = fixture.org;
    let valid = png(144, 144);
    let nonsquare = png(144, 145);
    let foreign_tenant = Uuid::now_v7();
    let (valid_len, nonsquare_len) = (valid.len(), nonsquare.len());
    fixture.owner.batch_execute(&format!(
        "INSERT INTO mp_miniapp.miniapp (tenant_id, org_id, app_id, name)
               VALUES ('{tenant}', '{org}', 'mp_app_other_fixture', 'Taken');
         INSERT INTO mp_platform.platform_settings (key,value)
               VALUES ('categories','[\"tools\"]');
         INSERT INTO public.tenants (id,name,domain)
               VALUES ('{foreign_tenant}','Icon tenant','foreign-icon.fixture.test');
         INSERT INTO public.users (id,tenant_id,username,email,password_hash)
               VALUES (904,'{foreign_tenant}','uploader','uploader@fixture.test','fixture');
         INSERT INTO public.files
               (tenant_id,file_id,original_name,file_size,md5_hash,mime_type,bucket,storage_path,upload_status,uploader_id)
               VALUES
               ('{tenant}','valid-icon','icon.png',{valid_len},'fixture','image/png','image','image/valid-icon','completed',901),
               ('{tenant}','nonsquare-icon','icon.png',{nonsquare_len},'fixture','image/png','image','image/nonsquare-icon','completed',901),
               ('{tenant}','oversized-icon','icon.png',524289,'fixture','image/png','image','image/oversized-icon','completed',901),
               ('{tenant}','wrong-format','icon.jpg',{valid_len},'fixture','image/jpeg','image','image/wrong-format','completed',901),
               ('{foreign_tenant}','foreign-icon','icon.png',{valid_len},'fixture','image/png','image','image/foreign-icon','completed',904);"
    )).unwrap();
    let mut conn = fixture.runtime();
    let app_ref = fixture.app_ref.as_str();

    let duplicate = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, app_ref, &rename(4, "Taken"), None)
    });
    assert!(matches!(
        duplicate,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::MiniAppNameTaken
    ));
    let unknown = DevAppsUpdateRequest {
        category: Some("not-in-catalog".into()),
        ..rename(4, "Updated")
    };
    let result = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, app_ref, &unknown, None)
    });
    assert!(matches!(
        result,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::InvalidParams
    ));

    let mut patch = DevAppsUpdateRequest {
        category: Some("tools".into()),
        description: Some("Updated description".into()),
        icon_file_id: Some("oversized-icon".into()),
        ..rename(4, "Updated")
    };
    let oversized = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    });
    assert!(matches!(
        oversized,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::FileTooLarge
    ));

    patch.icon_file_id = Some("foreign-icon".into());
    let foreign = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    });
    assert!(matches!(
        foreign,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::FileNotFound
    ));

    patch.icon_file_id = Some("wrong-format".into());
    let mislabeled = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    })
    .unwrap();
    assert!(matches!(
        mislabeled.verify(&valid),
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::FileTypeNotAllowed
    ));

    patch.icon_file_id = Some("nonsquare-icon".into());
    let nonsquare_icon = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    })
    .unwrap();
    assert!(matches!(
        nonsquare_icon.verify(&nonsquare),
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::InvalidParams
    ));

    patch.icon_file_id = Some("valid-icon".into());
    let unverified = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, app_ref, &patch, None)
    });
    assert!(matches!(
        unverified,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::InvalidParams
    ));
    let proof = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    })
    .unwrap()
    .verify(&valid)
    .unwrap();
    fixture.owner.batch_execute(
        "UPDATE public.files SET updated_at = updated_at + interval '1 second' WHERE file_id = 'valid-icon'",
    ).unwrap();
    let stale_proof = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, app_ref, &patch, Some(&proof))
    });
    assert!(matches!(
        stale_proof,
        Err(AppMetadataError::Rejected(error)) if error.code == ErrorCode::InvalidParams
    ));
    let proof = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, app_ref, &patch)
    })
    .unwrap()
    .verify(&valid)
    .unwrap();
    let response = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, app_ref, &patch, Some(&proof))
    })
    .unwrap();
    assert_eq!(response.revision, 5);
    assert_eq!(response.name, "Updated");
    assert_eq!(response.description.as_deref(), Some("Updated description"));
    assert_eq!(response.category.as_deref(), Some("tools"));
    assert_eq!(response.icon_file_id.as_deref(), Some("valid-icon"));

    let renamed = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(
            conn,
            tenant,
            901,
            "metadata-app",
            &rename(5, "Renamed"),
            None,
        )
    })
    .unwrap();
    assert_eq!(renamed.revision, 6);
    assert_eq!(renamed.description, response.description);
    assert_eq!(renamed.category, response.category);
    assert_eq!(renamed.icon_file_id, response.icon_file_id);
}

/// A JPEG uploaded with the legacy file API is accepted and stored by its internal UUID.
#[test]
fn should_return_public_file_id_when_icon_was_selected_by_uuid() {
    let mut fixture = AppFixture::new();
    let tenant = fixture.tenant;
    let file = Uuid::now_v7();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
        .encode(&vec![64; 144 * 144], 144, 144, image::ExtendedColorType::L8)
        .unwrap();
    fixture.owner
        .batch_execute(&format!(
            "INSERT INTO public.files
                (id,tenant_id,file_id,original_name,file_size,md5_hash,mime_type,bucket,storage_path,upload_status,uploader_id)
             VALUES
                ('{file}','{tenant}','jpeg-icon','icon.jpg',{},'fixture','image/jpeg','image','image/jpeg-icon','completed',901)",
            jpeg.len(),
        ))
        .unwrap();
    let mut conn = fixture.runtime();
    let request = DevAppsUpdateRequest {
        expected_revision: 4,
        name: None,
        description: None,
        category: None,
        icon_file_id: Some(file.to_string()),
    };
    let proof = TenantTx::run_with(&mut conn, tenant, |conn| {
        prepare_icon_in(conn, tenant, 901, &fixture.app_ref, &request)
    })
    .unwrap()
    .verify(&jpeg)
    .unwrap();
    let updated = TenantTx::run_with(&mut conn, tenant, |conn| {
        update_in(conn, tenant, 901, &fixture.app_ref, &request, Some(&proof))
    })
    .unwrap();
    assert_eq!(updated.icon_file_id.as_deref(), Some("jpeg-icon"));
    assert_eq!(updated.revision, 5);
    assert_eq!(updated.name, "Original");
    let persisted = diesel::sql_query(
        "SELECT count(*) AS count FROM mp_miniapp.miniapp WHERE id = $1 AND icon_file_id = $2",
    )
    .bind::<diesel::sql_types::Uuid, _>(fixture.app)
    .bind::<diesel::sql_types::Uuid, _>(file)
    .get_result::<Count>(&mut fixture.owner)
    .unwrap();
    assert_eq!(persisted.count, 1);
}

#[derive(QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
}
