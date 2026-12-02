//! `message_ops_handlers` tests: account.

use super::*;
use im_protocol::protocol::{
    PhotosUploadContactProfilePhotoRequest, PhotosUploadContactProfilePhotoResponse,
};

#[test]
fn users_get_full_user_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = UsersGetFullUserHandler::new(user_repo, connection_manager);
    assert_eq!(handler.method_id(), ApiMethodId::ApiUsersGetfulluser as i32);
}

#[test]
fn account_send_change_phone_code_method_id() {
    let handler = AccountSendChangePhoneCodeHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSendchangephonecode as i32
    );
}

#[test]
fn account_change_phone_method_id() {
    let handler = AccountChangePhoneHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountChangephone as i32
    );
}

#[test]
fn account_send_confirm_phone_code_method_id() {
    let handler = AccountSendConfirmPhoneCodeHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSendconfirmphonecode as i32
    );
}

#[test]
fn account_confirm_phone_method_id() {
    let handler = AccountConfirmPhoneHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountConfirmphone as i32
    );
}

#[test]
fn account_send_verify_phone_code_method_id() {
    let handler = AccountSendVerifyPhoneCodeHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSendverifyphonecode as i32
    );
}

#[test]
fn account_verify_phone_method_id() {
    let handler = AccountVerifyPhoneHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountVerifyphone as i32
    );
}

#[test]
fn account_send_verify_email_code_method_id() {
    let handler = AccountSendVerifyEmailCodeHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSendverifyemailcode as i32
    );
}

#[test]
fn account_verify_email_method_id() {
    let handler = AccountVerifyEmailHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountVerifyemail as i32
    );
}

#[test]
fn account_update_profile_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = AccountUpdateProfileHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountUpdateprofile as i32
    );
}

#[test]
fn account_update_status_method_id() {
    let handler = AccountUpdateStatusHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountUpdatestatus as i32
    );
}

#[test]
fn account_check_username_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = AccountCheckUsernameHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountCheckusername as i32
    );
}

#[test]
fn account_update_username_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = AccountUpdateUsernameHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountUpdateusername as i32
    );
}

#[test]
fn account_delete_account_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = AccountDeleteAccountHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountDeleteaccount as i32
    );
}

#[test]
fn photos_update_profile_photo_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = PhotosUpdateProfilePhotoHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiPhotosUpdateprofilephoto as i32
    );
}

#[test]
fn photos_upload_profile_photo_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = PhotosUploadProfilePhotoHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiPhotosUploadprofilephoto as i32
    );
}

#[test]
fn photos_upload_contact_profile_photo_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = PhotosUploadContactProfilePhotoHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32
    );
}

#[test]
fn photos_delete_photos_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = PhotosDeletePhotosHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiPhotosDeletephotos as i32
    );
}

#[test]
fn photos_get_user_photos_method_id() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let user_repo = make_user_repo_with_mapping(&connection_manager, 42, "user_42", None);
    let handler = PhotosGetUserPhotosHandler::new(user_repo, connection_manager);
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiPhotosGetuserphotos as i32
    );
}

#[test]
fn account_set_privacy_method_id() {
    let handler = AccountSetPrivacyHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSetprivacy as i32
    );
}

#[test]
fn account_get_privacy_method_id() {
    let handler = AccountGetPrivacyHandler::new(Arc::new(StubContactRepo::default()));
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetprivacy as i32
    );
}

#[test]
fn account_update_notify_settings_method_id() {
    let handler = AccountUpdateNotifySettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountUpdatenotifysettings as i32
    );
}

#[test]
fn account_get_notify_settings_method_id() {
    let handler = AccountGetNotifySettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetnotifysettings as i32
    );
}

#[test]
fn account_reset_notify_settings_method_id() {
    let handler = AccountResetNotifySettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountResetnotifysettings as i32
    );
}

#[test]
fn account_get_global_privacy_settings_method_id() {
    let handler = AccountGetGlobalPrivacySettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetglobalprivacysettings as i32
    );
}

#[test]
fn account_set_global_privacy_settings_method_id() {
    let handler = AccountSetGlobalPrivacySettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountSetglobalprivacysettings as i32
    );
}

#[test]
fn account_get_authorizations_method_id() {
    let handler = AccountGetAuthorizationsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetauthorizations as i32
    );
}

#[test]
fn account_reset_authorization_method_id() {
    let handler = AccountResetAuthorizationHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountResetauthorization as i32
    );
}

#[test]
fn account_get_password_method_id() {
    let handler = AccountGetPasswordHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetpassword as i32
    );
}

#[test]
fn account_get_password_settings_method_id() {
    let handler = AccountGetPasswordSettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGetpasswordsettings as i32
    );
}

#[test]
fn account_update_password_settings_method_id() {
    let handler = AccountUpdatePasswordSettingsHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountUpdatepasswordsettings as i32
    );
}

#[test]
fn account_get_tmp_password_method_id() {
    let handler = AccountGetTmpPasswordHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountGettmppassword as i32
    );
}

#[test]
fn account_confirm_password_email_method_id() {
    let handler = AccountConfirmPasswordEmailHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountConfirmpasswordemail as i32
    );
}

#[test]
fn account_resend_password_email_method_id() {
    let handler = AccountResendPasswordEmailHandler::new();
    assert_eq!(
        handler.method_id(),
        ApiMethodId::ApiAccountResendpasswordemail as i32
    );
}

#[test]
fn account_update_status_fails_closed_without_persisted_presence() {
    let handler = AccountUpdateStatusHandler::new();
    let req = AccountUpdateStatusRequest { offline: true };
    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountUpdatestatus as i32),
            &req.encode_to_vec(),
        )
        .expect_err("presence changes must not publish without durable scoped state");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
}

#[test]
fn account_update_profile_updates_real_name() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id: Uuid::new_v4(),
        username: "alice_1".to_string(),
        email: "alice_1@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: Some("Alice".to_string()),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = AccountUpdateProfileHandler::new(repo.clone(), connection_manager.clone());
    let req = AccountUpdateProfileRequest {
        first_name: Some("Alice".to_string()),
        last_name: Some("Wonder".to_string()),
        about: None,
        gender: None,
        age: None,
        region: None,
    };

    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountUpdateprofile as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = AccountUpdateProfileResponse::decode(resp.as_slice()).unwrap();
    let result = decoded.result.expect("missing updateProfile user");
    match result.kind {
        Some(user::Kind::User(UserCtor {
            first_name,
            last_name,
            ..
        })) => {
            assert_eq!(first_name.as_deref(), Some("Alice"));
            assert_eq!(last_name.as_deref(), Some("Wonder"));
        }
        other => panic!("unexpected account.updateProfile result: {:?}", other),
    }

    let updated = block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .expect("updated user not found");
    assert_eq!(updated.real_name.as_deref(), Some("Alice Wonder"));
}

#[test]
fn users_get_full_user_does_not_return_unscoped_profile_metadata() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id: Uuid::new_v4(),
        username: "profile_user".to_string(),
        email: "profile_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: Some("Alice Wonder".to_string()),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });
    let handler = UsersGetFullUserHandler::new(repo, connection_manager);
    let req = UsersGetFullUserRequest {
        id: Some(make_input_user(42)),
    };

    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiUsersGetfulluser as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = UsersGetFullUserResponse::decode(resp.as_slice()).unwrap();

    let result = decoded.result.expect("missing users.getFullUser result");
    let full = match result.kind {
        Some(users_user_full::Kind::UsersUserFull(inner)) => inner
            .full_user
            .expect("missing full user in users.getFullUser"),
        other => panic!("unexpected users.getFullUser result: {:?}", other),
    };

    match full.kind {
        Some(user_full::Kind::UserFull(inner)) => {
            assert_eq!(inner.id, 42);
            assert_eq!(inner.about, None);
            assert_eq!(inner.gender, None);
            assert_eq!(inner.age, None);
            assert_eq!(inner.region, None);
        }
        other => panic!("unexpected userFull payload: {:?}", other),
    }
}

#[tokio::test]
async fn should_keep_platform_profile_lookup_scoped_when_legacy_mapping_exists() {
    use im_protocol::protocol::{api_response, ApiRequest};
    use im_protocol::server::session_auth::{AuthenticatedIdentity, PlatformChannelBinding};
    use im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig};

    let connections = Arc::new(ConnectionManager::new());
    let repository = make_user_repo_with_mapping(&connections, 42, "legacy_user", None);
    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    server
        .rpc_server_mut()
        .register_handler(Box::new(UsersGetFullUserHandler::new(
            repository,
            connections,
        )));
    let platform = AuthenticatedIdentity {
        user_id: 42,
        device_id: 1,
        session_id: 1,
        app_id: 701,
        auth_session_id: Uuid::new_v4().to_string(),
        tenant_id: Uuid::new_v4().to_string(),
        session_expires_at_us: i64::MAX,
        platform_binding: Some(PlatformChannelBinding {
            noise_key_hash: [7; 32],
            device_auth_session_id: None,
        }),
        ..Default::default()
    };
    let request = ApiRequest {
        request_id: 1,
        method: "users.getFullUser".into(),
        method_id: ApiMethodId::ApiUsersGetfulluser as i32,
        app_id: 701,
        request_time: now_ts(),
        params: UsersGetFullUserRequest {
            id: Some(make_input_user(42)),
        }
        .encode_to_vec(),
        ..Default::default()
    };

    let scoped = server
        .dispatch_identified_request("platform-profile", 1, 1, Some(&platform), request.clone())
        .await;
    assert!(
        matches!(scoped.result, Some(api_response::Result::Error(error))
        if error.code == 404 && error.message.contains("user not found"))
    );
    let legacy = AuthenticatedIdentity {
        platform_binding: None,
        ..platform
    };
    let legacy_reply = server
        .dispatch_identified_request("legacy-profile", 1, 1, Some(&legacy), request)
        .await;
    let Some(api_response::Result::Data(bytes)) = legacy_reply.result else {
        panic!("expected a legacy profile reply");
    };
    let reply = UsersGetFullUserResponse::decode(bytes.as_slice()).unwrap();
    let Some(users_user_full::Kind::UsersUserFull(result)) = reply.result.unwrap().kind else {
        panic!("expected the legacy user projection");
    };
    assert!(matches!(&result.users[0].kind,
        Some(user::Kind::User(user)) if user.username.as_deref() == Some("legacy_user")));
}

#[test]
fn account_phone_verification_handlers_fail_closed_without_scoped_state() {
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountSendchangephonecode as i32,
            Box::new(AccountSendChangePhoneCodeHandler::new()),
            AccountSendChangePhoneCodeRequest {
                phone_number: "+8613800138000".to_string(),
                settings: None,
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountChangephone as i32,
            Box::new(AccountChangePhoneHandler::new()),
            AccountChangePhoneRequest {
                phone_number: "+8613800138000".to_string(),
                phone_code_hash: "hash".to_string(),
                phone_code: "12345".to_string(),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountSendconfirmphonecode as i32,
            Box::new(AccountSendConfirmPhoneCodeHandler::new()),
            AccountSendConfirmPhoneCodeRequest {
                hash: "hash".to_string(),
                settings: None,
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountConfirmphone as i32,
            Box::new(AccountConfirmPhoneHandler::new()),
            AccountConfirmPhoneRequest {
                phone_code_hash: "hash".to_string(),
                phone_code: "12345".to_string(),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountSendverifyphonecode as i32,
            Box::new(AccountSendVerifyPhoneCodeHandler::new()),
            AccountSendVerifyPhoneCodeRequest {
                phone_number: "+8613800138000".to_string(),
                settings: None,
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountVerifyphone as i32,
            Box::new(AccountVerifyPhoneHandler::new()),
            AccountVerifyPhoneRequest {
                phone_number: "+8613800138000".to_string(),
                phone_code_hash: "hash".to_string(),
                phone_code: "12345".to_string(),
            }
            .encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_email_verification_handlers_fail_closed_without_scoped_state() {
    let purpose = EmailVerifyPurpose {
        kind: Some(email_verify_purpose::Kind::EmailVerifyPurposeLoginChange(
            EmailVerifyPurposeLoginChangeCtor {},
        )),
    };
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountSendverifyemailcode as i32,
            Box::new(AccountSendVerifyEmailCodeHandler::new()),
            AccountSendVerifyEmailCodeRequest {
                purpose: Some(purpose.clone()),
                email: "tester@example.com".to_string(),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountVerifyemail as i32,
            Box::new(AccountVerifyEmailHandler::new()),
            AccountVerifyEmailRequest {
                purpose: Some(purpose),
                verification: Some(EmailVerification {
                    kind: Some(email_verification::Kind::EmailVerificationCode(
                        EmailVerificationCodeCtor {
                            code: "123456".to_string(),
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountConfirmpasswordemail as i32,
            Box::new(AccountConfirmPasswordEmailHandler::new()),
            AccountConfirmPasswordEmailRequest {
                code: "123456".to_string(),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountResendpasswordemail as i32,
            Box::new(AccountResendPasswordEmailHandler::new()),
            AccountResendPasswordEmailRequest {}.encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_update_profile_metadata_fails_closed_without_scoped_storage() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id: Uuid::new_v4(),
        username: "profile_meta".to_string(),
        email: "profile_meta@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: Some("Meta User".to_string()),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = AccountUpdateProfileHandler::new(repo.clone(), connection_manager);
    let req = AccountUpdateProfileRequest {
        first_name: None,
        last_name: None,
        about: Some("hello".to_string()),
        gender: Some("female".to_string()),
        age: Some(23),
        region: Some("CN-Guangdong".to_string()),
    };

    let error = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountUpdateprofile as i32),
            &req.encode_to_vec(),
        )
        .expect_err("unscoped profile metadata must not be persisted");
    assert!(matches!(error, ProtocolError::RpcError { code: 501, .. }));
    assert_eq!(
        block_on_repo(repo.find_by_id(business_user_id))
            .unwrap()
            .expect("user should remain available")
            .real_name
            .as_deref(),
        Some("Meta User")
    );
}

#[test]
fn account_update_profile_rejects_invalid_age() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id: Uuid::new_v4(),
        username: "age_check".to_string(),
        email: "age_check@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = AccountUpdateProfileHandler::new(repo, connection_manager);
    let req = AccountUpdateProfileRequest {
        first_name: None,
        last_name: None,
        about: None,
        gender: None,
        age: Some(151),
        region: None,
    };

    let err = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountUpdateprofile as i32),
            &req.encode_to_vec(),
        )
        .expect_err("invalid age should fail");
    match err {
        ProtocolError::RpcError { code, .. } => assert_eq!(code, 501),
        other => panic!("unexpected account.updateProfile error: {:?}", other),
    }
}

#[test]
fn account_check_and_update_username_roundtrip() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();

    let caller_business_id = 1002_i64;
    connection_manager.set_protocol_user_id(caller_business_id, 42);
    repo.insert(UserEntity {
        id: caller_business_id,
        tenant_id,
        username: "alice_1".to_string(),
        email: "alice_1@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: Some("Alice".to_string()),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    repo.insert(UserEntity {
        id: 9999_i64,
        tenant_id,
        username: "taken_name".to_string(),
        email: "taken@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: Some("Taken".to_string()),
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let check_handler = AccountCheckUsernameHandler::new(repo.clone(), connection_manager.clone());
    let available_resp = check_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountCheckusername as i32),
            &AccountCheckUsernameRequest {
                username: "fresh_name".to_string(),
            }
            .encode_to_vec(),
        )
        .unwrap();
    let available_decoded =
        AccountCheckUsernameResponse::decode(available_resp.as_slice()).unwrap();
    assert!(available_decoded.result);

    let taken_resp = check_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountCheckusername as i32),
            &AccountCheckUsernameRequest {
                username: "taken_name".to_string(),
            }
            .encode_to_vec(),
        )
        .unwrap();
    let taken_decoded = AccountCheckUsernameResponse::decode(taken_resp.as_slice()).unwrap();
    assert!(!taken_decoded.result);

    let update_handler = AccountUpdateUsernameHandler::new(repo.clone(), connection_manager);
    let update_resp = update_handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountUpdateusername as i32),
            &AccountUpdateUsernameRequest {
                username: "fresh_name".to_string(),
            }
            .encode_to_vec(),
        )
        .unwrap();
    let update_decoded = AccountUpdateUsernameResponse::decode(update_resp.as_slice()).unwrap();
    let result = update_decoded
        .result
        .expect("missing account.updateUsername result");
    match result.kind {
        Some(user::Kind::User(UserCtor { username, .. })) => {
            assert_eq!(username.as_deref(), Some("fresh_name"));
        }
        other => panic!("unexpected account.updateUsername result: {:?}", other),
    }
}

/// Verifies that the dispatcher keeps platform sessions out of the legacy account directory.
#[tokio::test]
async fn should_keep_platform_identity_out_of_legacy_account_operations() {
    use im_protocol::protocol::{api_response, ApiRequest};
    use im_protocol::server::session_auth::{AuthenticatedIdentity, PlatformChannelBinding};
    use im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig};

    let connections = Arc::new(ConnectionManager::new());
    let repository = make_user_repo_with_mapping(&connections, 42, "legacy_user", None);
    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    let handlers: [(&str, Box<dyn RpcHandler>, Vec<u8>); 4] = [
        (
            "account.updateProfile",
            Box::new(AccountUpdateProfileHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            AccountUpdateProfileRequest {
                first_name: Some("Changed".into()),
                ..Default::default()
            }
            .encode_to_vec(),
        ),
        (
            "account.checkUsername",
            Box::new(AccountCheckUsernameHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            AccountCheckUsernameRequest {
                username: "legacy_user".into(),
            }
            .encode_to_vec(),
        ),
        (
            "account.updateUsername",
            Box::new(AccountUpdateUsernameHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            AccountUpdateUsernameRequest {
                username: "updated_user".into(),
            }
            .encode_to_vec(),
        ),
        (
            "account.deleteAccount",
            Box::new(AccountDeleteAccountHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            AccountDeleteAccountRequest::default().encode_to_vec(),
        ),
    ];
    let platform = AuthenticatedIdentity {
        user_id: 42,
        device_id: 1,
        session_id: 1,
        app_id: 701,
        auth_session_id: Uuid::new_v4().to_string(),
        tenant_id: Uuid::new_v4().to_string(),
        session_expires_at_us: i64::MAX,
        platform_binding: Some(PlatformChannelBinding {
            noise_key_hash: [7; 32],
            device_auth_session_id: None,
        }),
        ..Default::default()
    };
    let business_id = connections.get_user_id_by_protocol_id(42).unwrap();
    for (index, (method, handler, params)) in handlers.into_iter().enumerate() {
        let method_id = handler.method_id();
        server.rpc_server_mut().register_handler(handler);
        let response = server
            .dispatch_identified_request(
                "platform-account",
                1,
                1,
                Some(&platform),
                ApiRequest {
                    request_id: index as i64 + 1,
                    method: method.into(),
                    method_id,
                    app_id: 701,
                    request_time: now_ts(),
                    params,
                    ..Default::default()
                },
            )
            .await;
        assert!(
            matches!(response.result, Some(api_response::Result::Error(error)) if error.code == 501),
            "expected the platform session to be rejected by {method}"
        );
    }

    assert_eq!(
        connections.get_user_id_by_protocol_id(42),
        Some(business_id)
    );
    let legacy = repository.find_by_id(business_id).await.unwrap().unwrap();
    assert_eq!(legacy.username, "legacy_user");
    assert_eq!(legacy.real_name, None);
}

#[test]
fn account_delete_account_soft_deletes_user() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "to_delete".to_string(),
        email: "to_delete@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = AccountDeleteAccountHandler::new(repo.clone(), connection_manager.clone());
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountDeleteaccount as i32),
            &AccountDeleteAccountRequest {
                reason: "cleanup".to_string(),
                password: None,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = AccountDeleteAccountResponse::decode(resp.as_slice()).unwrap();
    assert!(decoded.result);
    assert!(block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .is_none());
    assert!(connection_manager.get_user_id_by_protocol_id(42).is_none());
}

#[test]
fn photos_update_profile_photo_updates_avatar() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "avatar_user".to_string(),
        email: "avatar_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = PhotosUpdateProfilePhotoHandler::new(repo.clone(), connection_manager);
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiPhotosUpdateprofilephoto as i32),
            &PhotosUpdateProfilePhotoRequest {
                fallback: Some(false),
                bot: None,
                id: Some(make_input_photo(9001)),
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = PhotosUpdateProfilePhotoResponse::decode(resp.as_slice()).unwrap();
    let result = decoded
        .result
        .expect("missing photos.updateProfilePhoto result");
    match result.kind {
        Some(photos_photo::Kind::PhotosPhoto(inner)) => match inner.photo.and_then(|p| p.kind) {
            Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })) => assert_eq!(id, 9001),
            other => panic!("unexpected photo result: {:?}", other),
        },
        other => panic!("unexpected photos.updateProfilePhoto result: {:?}", other),
    }

    let updated_user = block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .expect("updated user not found");
    assert_eq!(updated_user.avatar.as_deref(), Some("photo:9001"));
}

/// Ensures photo routes choose an authorized account before accessing the native avatar.
#[tokio::test]
async fn should_authorize_legacy_avatar_routes_before_using_the_directory() {
    use im_protocol::protocol::{api_response, ApiRequest};
    use im_protocol::server::session_auth::{AuthenticatedIdentity, PlatformChannelBinding};
    use im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig};

    let connections = Arc::new(ConnectionManager::new());
    let repository = make_user_repo_with_mapping(&connections, 42, "legacy_photo", None);
    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    let contact_upload = PhotosUploadContactProfilePhotoRequest {
        user_id: Some(make_input_user(42)),
        file: Some(make_input_file(8)),
        ..Default::default()
    }
    .encode_to_vec();
    let cases: [(&str, Box<dyn RpcHandler>, Vec<u8>); 5] = [
        (
            "photos.updateProfilePhoto",
            Box::new(PhotosUpdateProfilePhotoHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            PhotosUpdateProfilePhotoRequest {
                id: Some(make_input_photo(8)),
                ..Default::default()
            }
            .encode_to_vec(),
        ),
        (
            "photos.uploadProfilePhoto",
            Box::new(PhotosUploadProfilePhotoHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            PhotosUploadProfilePhotoRequest {
                file: Some(make_input_file(8)),
                ..Default::default()
            }
            .encode_to_vec(),
        ),
        (
            "photos.uploadContactProfilePhoto",
            Box::new(PhotosUploadContactProfilePhotoHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            contact_upload.clone(),
        ),
        (
            "photos.deletePhotos",
            Box::new(PhotosDeletePhotosHandler::new(
                repository.clone(),
                connections.clone(),
            )),
            PhotosDeletePhotosRequest {
                id: vec![make_input_photo(8)],
            }
            .encode_to_vec(),
        ),
        (
            "photos.getUserPhotos",
            Box::new(PhotosGetUserPhotosHandler::new(
                repository.clone(),
                connections,
            )),
            PhotosGetUserPhotosRequest {
                user_id: Some(make_input_user(42)),
                limit: 1,
                ..Default::default()
            }
            .encode_to_vec(),
        ),
    ];
    let platform = AuthenticatedIdentity {
        user_id: 42,
        device_id: 1,
        session_id: 1,
        app_id: 701,
        auth_session_id: Uuid::new_v4().to_string(),
        tenant_id: Uuid::new_v4().to_string(),
        session_expires_at_us: i64::MAX,
        platform_binding: Some(PlatformChannelBinding {
            noise_key_hash: [7; 32],
            device_auth_session_id: None,
        }),
        ..Default::default()
    };
    for (index, (method, handler, params)) in cases.into_iter().enumerate() {
        let method_id = handler.method_id();
        server.rpc_server_mut().register_handler(handler);
        let response = server
            .dispatch_identified_request(
                "platform-photo",
                1,
                1,
                Some(&platform),
                ApiRequest {
                    request_id: index as i64 + 1,
                    method_id,
                    method: method.into(),
                    app_id: 701,
                    request_time: now_ts(),
                    params,
                    ..Default::default()
                },
            )
            .await;
        assert!(
            matches!(response.result, Some(api_response::Result::Error(error)) if error.code == 501),
            "expected the platform session to be rejected by {method}"
        );
    }

    let unrelated = AuthenticatedIdentity {
        user_id: 43,
        platform_binding: None,
        ..platform
    };
    let response = server
        .dispatch_identified_request(
            "legacy-photo",
            1,
            1,
            Some(&unrelated),
            ApiRequest {
                request_id: 6,
                method_id: ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32,
                method: "photos.uploadContactProfilePhoto".into(),
                app_id: 701,
                request_time: now_ts(),
                params: contact_upload,
                ..Default::default()
            },
        )
        .await;
    assert!(
        matches!(response.result, Some(api_response::Result::Error(error)) if error.code == 403)
    );
    assert_eq!(
        repository.find_by_id(42).await.unwrap().unwrap().avatar,
        None
    );
}

#[test]
fn photos_upload_profile_photo_updates_avatar() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "avatar_user".to_string(),
        email: "avatar_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = PhotosUploadProfilePhotoHandler::new(repo.clone(), connection_manager);
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiPhotosUploadprofilephoto as i32),
            &PhotosUploadProfilePhotoRequest {
                fallback: Some(false),
                bot: None,
                file: Some(make_input_file(9101)),
                video: None,
                video_start_ts: None,
                video_emoji_markup: None,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = PhotosUploadProfilePhotoResponse::decode(resp.as_slice()).unwrap();
    let result = decoded
        .result
        .expect("missing photos.uploadProfilePhoto result");
    match result.kind {
        Some(photos_photo::Kind::PhotosPhoto(inner)) => match inner.photo.and_then(|p| p.kind) {
            Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })) => assert_eq!(id, 9101),
            other => panic!("unexpected photo result: {:?}", other),
        },
        other => panic!("unexpected photos.uploadProfilePhoto result: {:?}", other),
    }

    let updated_user = block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .expect("updated user not found");
    assert_eq!(updated_user.avatar.as_deref(), Some("photo:9101"));
}

#[test]
fn photos_upload_contact_profile_photo_updates_avatar() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "avatar_user".to_string(),
        email: "avatar_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: None,
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = PhotosUploadContactProfilePhotoHandler::new(repo.clone(), connection_manager);
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiPhotosUploadcontactprofilephoto as i32),
            &PhotosUploadContactProfilePhotoRequest {
                suggest: Some(false),
                save: Some(false),
                user_id: Some(make_input_user(42)),
                file: Some(make_input_file(9201)),
                video: None,
                video_start_ts: None,
                video_emoji_markup: None,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = PhotosUploadContactProfilePhotoResponse::decode(resp.as_slice()).unwrap();
    let result = decoded
        .result
        .expect("missing photos.uploadContactProfilePhoto result");
    match result.kind {
        Some(photos_photo::Kind::PhotosPhoto(inner)) => match inner.photo.and_then(|p| p.kind) {
            Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })) => assert_eq!(id, 9201),
            other => panic!("unexpected photo result: {:?}", other),
        },
        other => panic!(
            "unexpected photos.uploadContactProfilePhoto result: {:?}",
            other
        ),
    }

    let updated_user = block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .expect("updated user not found");
    assert_eq!(updated_user.avatar.as_deref(), Some("photo:9201"));
}

#[test]
fn photos_delete_photos_clears_avatar() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "avatar_user".to_string(),
        email: "avatar_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: Some("photo:9001".to_string()),
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = PhotosDeletePhotosHandler::new(repo.clone(), connection_manager);
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiPhotosDeletephotos as i32),
            &PhotosDeletePhotosRequest {
                id: vec![make_input_photo(9001)],
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = PhotosDeletePhotosResponse::decode(resp.as_slice()).unwrap();
    assert_eq!(decoded.result, vec![9001]);

    let updated_user = block_on_repo(repo.find_by_id(business_user_id))
        .unwrap()
        .expect("updated user not found");
    assert_eq!(updated_user.avatar.as_deref(), Some(""));
}

#[test]
fn photos_get_user_photos_returns_avatar_photo() {
    let connection_manager = Arc::new(ConnectionManager::new());
    let repo = Arc::new(StubUserRepo::default());
    let tenant_id = Uuid::new_v4();
    let business_user_id = 1001_i64;
    connection_manager.set_protocol_user_id(business_user_id, 42);
    repo.insert(UserEntity {
        id: business_user_id,
        tenant_id,
        username: "avatar_user".to_string(),
        email: "avatar_user@example.com".to_string(),
        password_hash: "hash".to_string(),
        real_name: None,
        avatar: Some("photo:9001".to_string()),
        phone: None,
        is_active: true,
        created_at: Utc::now(),
        updated_at: Utc::now(),
        deleted_at: None,
    });

    let handler = PhotosGetUserPhotosHandler::new(repo.clone(), connection_manager);
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiPhotosGetuserphotos as i32),
            &PhotosGetUserPhotosRequest {
                user_id: Some(make_input_user(42)),
                offset: 0,
                max_id: 0,
                limit: 10,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = PhotosGetUserPhotosResponse::decode(resp.as_slice()).unwrap();
    let result = decoded.result.expect("missing photos.getUserPhotos result");
    match result.kind {
        Some(photos_photos::Kind::PhotosPhotos(inner)) => {
            assert_eq!(inner.photos.len(), 1);
            match inner.photos[0].kind.as_ref() {
                Some(photo::Kind::PhotoEmpty(PhotoEmptyCtor { id })) => assert_eq!(*id, 9001),
                other => panic!("unexpected photo result: {:?}", other),
            }
        }
        other => panic!("unexpected photos.getUserPhotos result: {:?}", other),
    }
}

#[test]
fn account_set_privacy_roundtrip() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    let handler = AccountSetPrivacyHandler::new(Arc::clone(&contact_repo));

    let req = AccountSetPrivacyRequest {
        key: Some(make_input_privacy_key_status_timestamp()),
        rules: vec![
            make_input_privacy_rule_allow_all(),
            make_input_privacy_rule_allow_users(vec![1001, 1002]),
            make_input_privacy_rule_disallow_contacts(),
        ],
    };

    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountSetprivacy as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = AccountSetPrivacyResponse::decode(resp.as_slice()).unwrap();
    let result = decoded.result.expect("missing privacy result");
    match result.kind {
        Some(account_privacy_rules::Kind::AccountPrivacyRules(inner)) => {
            assert_eq!(inner.rules.len(), 3);
            assert_eq!(inner.users.len(), 2);
            assert!(matches!(
                inner.rules[0].kind,
                Some(privacy_rule::Kind::PrivacyValueAllowAll(
                    PrivacyValueAllowAllCtor {}
                ))
            ));
            assert!(matches!(
                inner.rules[2].kind,
                Some(privacy_rule::Kind::PrivacyValueDisallowContacts(
                    PrivacyValueDisallowContactsCtor {}
                ))
            ));
        }
        other => panic!("unexpected account privacy result: {:?}", other),
    }

    let persisted = block_on_repo(contact_repo.get_privacy_rules(42, "status_timestamp")).unwrap();
    assert_eq!(persisted.len(), 3);
}

#[test]
fn account_get_privacy_roundtrip() {
    let contact_repo: Arc<dyn ContactRepository> = Arc::new(StubContactRepo::default());
    block_on_repo(contact_repo.set_privacy_rules(
        42,
        "status_timestamp".to_string(),
        vec![
            PrivacyRuleEntity {
                variant: "allow_all".to_string(),
                user_ids: vec![],
                chat_ids: vec![],
            },
            PrivacyRuleEntity {
                variant: "allow_users".to_string(),
                user_ids: vec![1001, 1002],
                chat_ids: vec![],
            },
        ],
    ))
    .unwrap();

    let handler = AccountGetPrivacyHandler::new(Arc::clone(&contact_repo));
    let req = AccountGetPrivacyRequest {
        key: Some(make_input_privacy_key_status_timestamp()),
    };
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountGetprivacy as i32),
            &req.encode_to_vec(),
        )
        .unwrap();
    let decoded = AccountGetPrivacyResponse::decode(resp.as_slice()).unwrap();
    let result = decoded.result.expect("missing get privacy result");
    match result.kind {
        Some(account_privacy_rules::Kind::AccountPrivacyRules(inner)) => {
            assert_eq!(inner.rules.len(), 2);
            assert_eq!(inner.users.len(), 2);
        }
        other => panic!("unexpected get privacy result: {:?}", other),
    }
}

#[test]
fn account_notify_settings_handlers_fail_closed_without_scoped_state() {
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountUpdatenotifysettings as i32,
            Box::new(AccountUpdateNotifySettingsHandler::new()),
            AccountUpdateNotifySettingsRequest {
                peer: Some(make_input_notify_peer_user(1001)),
                settings: Some(make_input_peer_notify_settings(
                    Some(true),
                    Some(false),
                    Some(3600),
                    Some(true),
                    Some(false),
                )),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountGetnotifysettings as i32,
            Box::new(AccountGetNotifySettingsHandler::new()),
            AccountGetNotifySettingsRequest {
                peer: Some(make_input_notify_peer_user(1001)),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountResetnotifysettings as i32,
            Box::new(AccountResetNotifySettingsHandler::new()),
            AccountResetNotifySettingsRequest {}.encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_global_privacy_handlers_fail_closed_without_scoped_state() {
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountGetglobalprivacysettings as i32,
            Box::new(AccountGetGlobalPrivacySettingsHandler::new()),
            AccountGetGlobalPrivacySettingsRequest {}.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountSetglobalprivacysettings as i32,
            Box::new(AccountSetGlobalPrivacySettingsHandler::new()),
            AccountSetGlobalPrivacySettingsRequest {
                settings: Some(GlobalPrivacySettings {
                    kind: Some(global_privacy_settings::Kind::GlobalPrivacySettings(
                        GlobalPrivacySettingsCtor {
                            archive_and_mute_new_noncontact_peers: Some(true),
                            keep_archived_unmuted: Some(false),
                            keep_archived_folders: Some(true),
                            hide_read_marks: Some(false),
                            new_noncontact_peers_require_premium: Some(true),
                            display_gifts_button: Some(true),
                            noncontact_peers_paid_stars: Some(1024),
                            disallowed_gifts: None,
                        },
                    )),
                }),
            }
            .encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_authorization_handlers_fail_closed_without_scoped_sessions() {
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountGetauthorizations as i32,
            Box::new(AccountGetAuthorizationsHandler::new()),
            AccountGetAuthorizationsRequest {}.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountResetauthorization as i32,
            Box::new(AccountResetAuthorizationHandler::new()),
            AccountResetAuthorizationRequest { hash: 8001 }.encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(
                &context_for_user_session(42, 8002, 6002, method_id),
                &payload
            ),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_password_state_handlers_fail_closed_without_scoped_state() {
    let cases: Vec<(i32, Box<dyn RpcHandler>, Vec<u8>)> = vec![
        (
            ApiMethodId::ApiAccountGetpassword as i32,
            Box::new(AccountGetPasswordHandler::new()),
            AccountGetPasswordRequest {}.encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountGetpasswordsettings as i32,
            Box::new(AccountGetPasswordSettingsHandler::new()),
            AccountGetPasswordSettingsRequest {
                password: Some(make_input_check_password_empty()),
            }
            .encode_to_vec(),
        ),
        (
            ApiMethodId::ApiAccountUpdatepasswordsettings as i32,
            Box::new(AccountUpdatePasswordSettingsHandler::new()),
            AccountUpdatePasswordSettingsRequest {
                password: Some(make_input_check_password_empty()),
                new_settings: Some(make_password_input_settings(
                    Some(vec![7]),
                    Some("h"),
                    Some("user@example.com"),
                )),
            }
            .encode_to_vec(),
        ),
    ];

    for (method_id, handler, payload) in cases {
        assert!(matches!(
            handler.handle(&context_for_user(42, method_id), &payload),
            Err(ProtocolError::RpcError { code: 501, .. })
        ));
    }
}

#[test]
fn account_get_tmp_password_returns_payload() {
    let handler = AccountGetTmpPasswordHandler::new();
    let now = now_ts() as i32;
    let resp = handler
        .handle(
            &context_for_user(42, ApiMethodId::ApiAccountGettmppassword as i32),
            &AccountGetTmpPasswordRequest {
                password: Some(make_input_check_password_empty()),
                period: 120,
            }
            .encode_to_vec(),
        )
        .unwrap();
    let decoded = AccountGetTmpPasswordResponse::decode(resp.as_slice()).unwrap();
    let result = decoded
        .result
        .expect("missing account.getTmpPassword result");
    match result.kind {
        Some(account_tmp_password::Kind::AccountTmpPassword(AccountTmpPasswordCtor {
            tmp_password,
            valid_until,
        })) => {
            assert!(!tmp_password.is_empty());
            assert!(valid_until >= now);
        }
        other => panic!("unexpected account.getTmpPassword result: {:?}", other),
    }
}

/// Ensures platform sessions cannot obtain the legacy temporary-password response.
#[tokio::test]
async fn should_deny_legacy_tmp_password_for_platform_sessions() {
    use im_protocol::protocol::{api_response, ApiRequest};
    use im_protocol::server::session_auth::{AuthenticatedIdentity, PlatformChannelBinding};
    use im_protocol::server::{InMemoryServerStorage, MessageServer, ServerConfig};

    let mut server = MessageServer::new(
        Arc::new(InMemoryServerStorage::new()),
        ServerConfig::default(),
    );
    server
        .rpc_server_mut()
        .register_handler(Box::new(AccountGetTmpPasswordHandler::new()));
    let platform = AuthenticatedIdentity {
        user_id: 42,
        device_id: 1,
        session_id: 1,
        app_id: 701,
        auth_session_id: Uuid::new_v4().to_string(),
        tenant_id: Uuid::new_v4().to_string(),
        session_expires_at_us: i64::MAX,
        platform_binding: Some(PlatformChannelBinding {
            noise_key_hash: [7; 32],
            device_auth_session_id: None,
        }),
        ..Default::default()
    };
    let response = server
        .dispatch_identified_request(
            "platform-account-settings",
            1,
            1,
            Some(&platform),
            ApiRequest {
                request_id: 1,
                method_id: ApiMethodId::ApiAccountGettmppassword as i32,
                method: "account.getTmpPassword".into(),
                app_id: 701,
                request_time: now_ts(),
                params: AccountGetTmpPasswordRequest {
                    password: Some(make_input_check_password_empty()),
                    period: 120,
                }
                .encode_to_vec(),
                ..Default::default()
            },
        )
        .await;
    assert!(
        matches!(response.result, Some(api_response::Result::Error(error)) if error.code == 501),
        "expected the platform session to be rejected by account.getTmpPassword"
    );
}
