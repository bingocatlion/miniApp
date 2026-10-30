/// POST /api/v1/admin/users
#[post("/api/v1/admin/users")]
pub async fn create_admin_user_profile(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    body: web::Json<AdminUserCreateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let payload = body.into_inner();

    let tenant_id = if user.tenant_id == uuid::Uuid::nil() {
        match payload.tenant_id {
            Some(value) if value != uuid::Uuid::nil() => value,
            _ => {
                let code = ErrorCode::InvalidParams;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({
                        "detail": "tenant_id is required for system admin",
                    }))
                    .to_response(code.http_status());
            }
        }
    } else {
        user.tenant_id
    };
    let username = payload.username.trim().to_string();
    let email = payload.email.trim().to_string();
    if username.is_empty() || email.is_empty() || payload.password.trim().is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({
                "detail": "username, email and password are required",
            }))
            .to_response(code.http_status());
    }
    if let Some(age) = payload.age {
        if age < 0 {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "age must be non-negative" }))
                .to_response(code.http_status());
        }
    }

    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let contact_repo = messaging_service
        .repository_manager()
        .database_manager()
        .contact_repository();

    match user_repo.username_exists(tenant_id, &username).await {
        Ok(true) => {
            let code = ErrorCode::UserExists;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Ok(false) => {}
        Err(err) => return repository_error_response(&i18n, &locale, err),
    }
    match user_repo.email_exists(tenant_id, &email).await {
        Ok(true) => {
            let code = ErrorCode::UserExists;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Ok(false) => {}
        Err(err) => return repository_error_response(&i18n, &locale, err),
    }

    let password_hash = match AuthService::new().hash_password(&payload.password) {
        Ok(value) => value,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };
    let metadata = StoredProfileMetadata {
        about: None,
        gender: normalize_optional_text(payload.gender),
        age: payload
            .age
            .and_then(|value| if value == 0 { None } else { Some(value) }),
        region: normalize_optional_text(payload.region),
    };
    let new_user = NewUserEntity {
        id: chrono::Utc::now().timestamp_millis(),
        tenant_id,
        username,
        email,
        password_hash,
        real_name: normalize_optional_text(payload.nickname),
        avatar: normalize_optional_text(payload.avatar),
        phone: normalize_optional_text(payload.phone),
        is_active: payload.is_active.unwrap_or(true),
    };

    match user_repo.create(new_user).await {
        Ok(created) => {
            let protocol_user_id =
                match resolve_profile_protocol_user_id(messaging_service.get_ref(), created.id)
                    .await
                {
                    Ok(value) => value,
                    Err(err) => return repository_error_response(&i18n, &locale, err),
                };
            if let Err(err) =
                save_profile_metadata(contact_repo.as_ref(), protocol_user_id, &metadata).await
            {
                // Profile metadata is optional for admin-created users and should not block user creation.
                log::warn!(
                    "create_admin_user_profile save metadata failed: user_id={}, protocol_user_id={}, error={:?}",
                    created.id,
                    protocol_user_id,
                    err
                );
            }
            if let Some(audit) = audit_manager {
                audit
                    .log_create(
                        user.tenant_id,
                        user.user_id,
                        "admin_user_profile",
                        &created.id.to_string(),
                        json!({
                            "path": req.path(),
                            "target_user_id": created.id,
                            "tenant_id": created.tenant_id,
                            "username": created.username,
                            "email": created.email,
                        }),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                map_admin_user_profile(created, metadata),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// GET /api/v1/admin/users
#[get("/api/v1/admin/users")]
pub async fn list_admin_users(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let query = web::Query::<AdminUserQuery>::from_query(req.query_string())
        .map(|value| value.into_inner())
        .unwrap_or_default();
    let tenant_filter = if user.tenant_id == uuid::Uuid::nil() {
        None
    } else {
        Some(user.tenant_id)
    };
    let pagination = normalize_pagination(
        parse_optional_u32(&query.page),
        parse_optional_u32(&query.page_size),
    );
    let filter = UserFilter {
        tenant_id: tenant_filter,
        username: normalize_optional_text(query.username.clone()),
        email: normalize_optional_text(query.email.clone()),
        search: normalize_optional_text(query.q.clone()),
        is_active: parse_optional_bool(&query.is_active),
    };

    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let contact_repo = messaging_service
        .repository_manager()
        .database_manager()
        .contact_repository();

    match user_repo.list(filter, pagination).await {
        Ok(result) => {
            let mut items = Vec::with_capacity(result.items.len());
            for user_entity in result.items {
                let protocol_user_id =
                    resolve_profile_protocol_user_id(messaging_service.get_ref(), user_entity.id)
                        .await
                        .unwrap_or_else(|err| {
                            log::warn!(
                                "list_admin_users fallback protocol_user_id for user_id={}: {:?}",
                                user_entity.id,
                                err
                            );
                            1
                        });
                let metadata = load_profile_metadata(contact_repo.as_ref(), protocol_user_id)
                    .await
                    .unwrap_or_else(|err| {
                        log::warn!(
                            "list_admin_users fallback metadata for user_id={}, protocol_user_id={}: {:?}",
                            user_entity.id,
                            protocol_user_id,
                            err
                        );
                        StoredProfileMetadata::default()
                    });
                items.push(map_admin_user_profile(user_entity, metadata));
            }
            HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                items,
                result.page as i32,
                result.page_size as i32,
                result.total,
            ))
        }
        Err(err) => {
            log::warn!(
                "list_admin_users failed: tenant_id={}, query={:?}, error={:?}",
                user.tenant_id,
                query,
                err
            );
            repository_error_response(&i18n, &locale, err)
        }
    }
}

/// GET /api/v1/admin/users/sessions
#[get("/api/v1/admin/users/sessions")]
pub async fn list_admin_user_sessions(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let query = web::Query::<AdminUserSessionQuery>::from_query(req.query_string())
        .map(|value| value.into_inner())
        .unwrap_or_default();
    let tenant_filter = if user.tenant_id == uuid::Uuid::nil() {
        None
    } else {
        Some(user.tenant_id)
    };
    let user_id_filter = query
        .user_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok());
    let pagination = normalize_pagination(
        parse_optional_u32(&query.page),
        parse_optional_u32(&query.page_size),
    );
    let refresh_repo = messaging_service
        .repository_manager()
        .database_manager()
        .auth_refresh_session_repository();
    let refresh_pagination = if normalize_optional_text(query.q.clone()).is_some() {
        // 搜索条件需要补齐用户名/邮箱后才能过滤，因此先取当前后端的候选集合，再统一分页。
        crate::repository::Pagination::new(1, 10_000)
    } else {
        pagination.clone()
    };
    match refresh_repo
        .list(
            crate::repository::AuthRefreshSessionFilter {
                tenant_id: tenant_filter,
                app_id: None,
                user_id: user_id_filter,
                device_id: None,
                revoked: None,
                active: parse_optional_bool(&query.is_active),
            },
            refresh_pagination,
        )
        .await
    {
        Ok(result) if !result.items.is_empty() => {
            let user_repo = messaging_service
                .repository_manager()
                .database_manager()
                .user_repository();
            let keyword =
                normalize_optional_text(query.q.clone()).map(|value| value.to_ascii_lowercase());
            let mut items = Vec::with_capacity(result.items.len());
            for session in result.items {
                let (username, email) = match user_repo.find_by_id(session.user_id).await {
                    Ok(Some(profile)) => (profile.username, profile.email),
                    Ok(None) => (String::new(), String::new()),
                    Err(err) => return repository_error_response(&i18n, &locale, err),
                };
                if let Some(keyword) = &keyword {
                    let matches = username.to_ascii_lowercase().contains(keyword)
                        || email.to_ascii_lowercase().contains(keyword)
                        || session.user_id.to_string().contains(keyword)
                        || session.token_hash.to_ascii_lowercase().contains(keyword)
                        || session.token_prefix.to_ascii_lowercase().contains(keyword);
                    if !matches {
                        continue;
                    }
                }
                items.push(map_admin_refresh_session_item(AdminRefreshSessionRow {
                    token_hash: session.token_hash,
                    tenant_id: session.tenant_id,
                    user_id: session.user_id,
                    username,
                    email,
                    created_at: session.created_at,
                    last_seen_at: session.last_seen_at,
                    expires_at: session.expires_at,
                    revoked_at: session.revoked_at,
                }));
            }
            let page = pagination.page.max(1);
            let page_size = pagination.page_size.max(1);
            let total = items.len() as i64;
            let page_items = items
                .into_iter()
                .skip(((page - 1) * page_size) as usize)
                .take(page_size as usize)
                .collect::<Vec<_>>();
            return HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                page_items,
                page as i32,
                page_size as i32,
                total,
            ));
        }
        Ok(_) => {}
        Err(err) => {
            log::warn!("query auth_refresh_sessions repository failed: {}", err);
        }
    }

    let filter = UserFilter {
        tenant_id: tenant_filter,
        search: normalize_optional_text(query.q.clone()),
        is_active: parse_optional_bool(&query.is_active),
        ..UserFilter::default()
    };
    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();

    let result = if let Some(user_id) = user_id_filter {
        match user_repo.find_by_id(user_id).await {
            Ok(Some(profile))
                if tenant_filter.is_none() || Some(profile.tenant_id) == tenant_filter =>
            {
                crate::repository::PagedResult::new(vec![profile], 1, &pagination)
            }
            Ok(Some(_)) | Ok(None) => {
                crate::repository::PagedResult::new(Vec::new(), 0, &pagination)
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    } else {
        match user_repo.list(filter, pagination.clone()).await {
            Ok(result) => result,
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    };

    let items = result
        .items
        .into_iter()
        .map(map_admin_user_session_item)
        .collect::<Vec<_>>();
    HttpResponse::Ok().json(PagedResponse::new(
        "success".to_string(),
        items,
        result.page as i32,
        result.page_size as i32,
        result.total,
    ))
}

/// DELETE /api/v1/admin/users/sessions/{session_id}
#[delete("/api/v1/admin/users/sessions/{session_id}")]
pub async fn revoke_admin_user_session(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<String>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let Some(session_id) = normalize_optional_text(Some(path.into_inner())) else {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "session_id is required" }))
            .to_response(code.http_status());
    };
    let Some(token_prefix) = session_id.strip_prefix("refresh:") else {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "only auth_refresh_sessions can be revoked" }))
            .to_response(code.http_status());
    };
    if token_prefix.len() < 12 {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "invalid refresh session identifier" }))
            .to_response(code.http_status());
    }

    let refresh_repo = messaging_service
        .repository_manager()
        .database_manager()
        .auth_refresh_session_repository();
    let row = match refresh_repo.get_by_token_prefix(token_prefix).await {
        Ok(Some(session)) => session,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "refresh session not found" }))
                .to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    if user.tenant_id != uuid::Uuid::nil() && row.tenant_id != user.tenant_id {
        let code = ErrorCode::PermissionDenied;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "session is not in current tenant" }))
            .to_response(code.http_status());
    }

    let revoked = match refresh_repo.revoke_by_hash(&row.token_hash).await {
        Ok(value) => value,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let mut audit_logged = false;
    if let Some(audit) = audit_manager {
        let log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            AuditAction::Delete,
            "user_refresh_session".to_string(),
            Some(session_id.clone()),
        )
        .with_details(json!({
            "session_id": session_id,
            "target_user_id": row.user_id,
            "revoked": revoked,
            "path": req.path(),
        }));
        audit.log(log).await;
        audit_logged = true;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminUserSessionRevokeResult {
            audit_logged,
            revoked,
            session_id,
            source: "auth_refresh_sessions".to_string(),
            user_id: row.user_id,
        },
    ))
}

/// DELETE /api/v1/admin/users/sessions/user/{user_id}
#[delete("/api/v1/admin/users/sessions/user/{user_id}")]
pub async fn revoke_admin_user_sessions_for_user(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let target_user_id = path.into_inner();
    if target_user_id <= 0 {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "user_id must be positive" }))
            .to_response(code.http_status());
    }

    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let target_user = match user_repo.find_by_id(target_user_id).await {
        Ok(Some(profile)) => profile,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "user not found" }))
                .to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    if user.tenant_id != uuid::Uuid::nil() && target_user.tenant_id != user.tenant_id {
        let code = ErrorCode::PermissionDenied;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "user is not in current tenant" }))
            .to_response(code.http_status());
    }

    let refresh_repo = messaging_service
        .repository_manager()
        .database_manager()
        .auth_refresh_session_repository();
    let revoked_count = match refresh_repo.revoke_for_user(target_user_id).await {
        Ok(value) => value,
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    let mut audit_logged = false;
    if let Some(audit) = audit_manager {
        let log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            AuditAction::Delete,
            "user_refresh_sessions".to_string(),
            Some(target_user_id.to_string()),
        )
        .with_details(json!({
            "target_user_id": target_user_id,
            "revoked_count": revoked_count,
            "path": req.path(),
        }));
        audit.log(log).await;
        audit_logged = true;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminUserSessionsRevokeResult {
            audit_logged,
            revoked_count,
            source: "auth_refresh_sessions".to_string(),
            user_id: target_user_id,
        },
    ))
}

/// DELETE /api/v1/admin/users/connections/{user_id}
#[delete("/api/v1/admin/users/connections/{user_id}")]
pub async fn disconnect_admin_user_connections(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let target_user_id = path.into_inner();
    if target_user_id <= 0 {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "user_id must be positive" }))
            .to_response(code.http_status());
    }

    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let target_user = match user_repo.find_by_id(target_user_id).await {
        Ok(Some(profile)) => profile,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "user not found" }))
                .to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    if user.tenant_id != uuid::Uuid::nil() && target_user.tenant_id != user.tenant_id {
        let code = ErrorCode::PermissionDenied;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "user is not in current tenant" }))
            .to_response(code.http_status());
    }

    let disconnected_count = messaging_service
        .connection_manager()
        .disconnect_user_connections(target_user_id);
    let request_id = uuid::Uuid::new_v4().to_string();
    let origin_node_id = std::env::var("CLUSTER_NODE_ID")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok();
    let cluster_delivery_mode = "updates_event_bus_best_effort".to_string();
    let remote_ack_status = "not_aggregated".to_string();
    messaging_service
        .protocol_server()
        .publish_admin_disconnect_user_connections_event(
            target_user_id,
            request_id.clone(),
            origin_node_id.clone(),
        );

    let mut audit_logged = false;
    if let Some(audit) = audit_manager {
        let log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            AuditAction::Delete,
            "user_online_connections".to_string(),
            Some(target_user_id.to_string()),
        )
        .with_details(json!({
            "target_user_id": target_user_id,
            "disconnected_count": disconnected_count,
            "source": "connection_manager",
            "close_command_sent": true,
            "cluster_event_published": true,
            "cluster_delivery_mode": cluster_delivery_mode,
            "remote_ack_status": remote_ack_status,
            "request_id": request_id,
            "origin_node_id": origin_node_id,
            "path": req.path(),
        }));
        audit.log(log).await;
        audit_logged = true;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminUserConnectionsDisconnectResult {
            audit_logged,
            cluster_delivery_mode,
            cluster_event_published: true,
            disconnected_count,
            origin_node_id,
            remote_ack_status,
            request_id,
            source: "connection_manager_close_command".to_string(),
            user_id: target_user_id,
        },
    ))
}

/// GET /api/v1/admin/users/devices
#[get("/api/v1/admin/users/devices")]
pub async fn list_admin_user_devices(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let query = web::Query::<AdminUserDeviceQuery>::from_query(req.query_string())
        .map(|value| value.into_inner())
        .unwrap_or_default();
    let tenant_filter = if user.tenant_id == uuid::Uuid::nil() {
        None
    } else {
        Some(user.tenant_id)
    };
    let user_id_filter = query
        .user_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok());
    let app_id_filter = query
        .app_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<i64>().ok());
    let pagination = normalize_pagination(
        parse_optional_u32(&query.page),
        parse_optional_u32(&query.page_size),
    );
    let filter = AdminUserDeviceListFilter {
        tenant_id: tenant_filter,
        user_id: user_id_filter,
        app_id: app_id_filter,
        q: normalize_optional_text(query.q.clone()),
        pagination,
    };

    let result = match query_admin_user_devices(messaging_service.get_ref(), filter).await {
        Ok(result) => result,
        Err(AdminUserDeviceListError::Repository(err)) => {
            return repository_error_response(&i18n, &locale, err);
        }
        Err(AdminUserDeviceListError::ReadModel(err)) => {
            let code = ErrorCode::General;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": err }))
                .to_response(code.http_status());
        }
    };

    HttpResponse::Ok().json(PagedResponse::new(
        "success".to_string(),
        result.items,
        result.page as i32,
        result.page_size as i32,
        result.total,
    ))
}

#[derive(Clone, Debug)]
struct AdminUserDeviceListFilter {
    tenant_id: Option<uuid::Uuid>,
    user_id: Option<i64>,
    app_id: Option<i64>,
    q: Option<String>,
    pagination: Pagination,
}

#[derive(Debug)]
enum AdminUserDeviceListError {
    Repository(RepositoryError),
    ReadModel(String),
}

/// Query the admin device control-plane read model, with repository fallback for non-SQL backends.
async fn query_admin_user_devices(
    messaging_service: &IntegratedMessagingService,
    filter: AdminUserDeviceListFilter,
) -> Result<crate::repository::PagedResult<AdminUserDeviceItem>, AdminUserDeviceListError> {
    if let Some(result) =
        query_admin_user_devices_from_sql_read_model(messaging_service, &filter).await?
    {
        return Ok(result);
    }

    query_admin_user_devices_from_account_baseline(messaging_service, filter).await
}

async fn query_admin_user_devices_from_sql_read_model(
    messaging_service: &IntegratedMessagingService,
    filter: &AdminUserDeviceListFilter,
) -> Result<Option<crate::repository::PagedResult<AdminUserDeviceItem>>, AdminUserDeviceListError> {
    #[cfg(feature = "diesel-backend")]
    {
        let Some(pool) = messaging_service
            .repository_manager()
            .database_manager()
            .diesel_pool()
            .cloned()
        else {
            return Ok(None);
        };

        let result = query_admin_user_device_profiles(
            pool,
            filter.tenant_id,
            filter.user_id,
            filter.app_id,
            filter.q.clone(),
            filter.pagination.clone(),
        )
        .await
        .map_err(AdminUserDeviceListError::ReadModel)?;

        if result.items.is_empty() {
            return Ok(None);
        }

        let token_map = query_device_push_token_map(messaging_service, &result.items)
            .await
            .map_err(AdminUserDeviceListError::Repository)?;
        Ok(Some(map_admin_user_device_profile_result(
            result, &token_map,
        )))
    }
    #[cfg(not(feature = "diesel-backend"))]
    {
        let _ = messaging_service;
        let _ = filter;
        Ok(None)
    }
}

fn map_admin_user_device_profile_result(
    result: crate::repository::PagedResult<AdminUserDeviceProfileRow>,
    token_map: &std::collections::HashMap<(i64, i64, i64), i64>,
) -> crate::repository::PagedResult<AdminUserDeviceItem> {
    crate::repository::PagedResult {
        items: result
            .items
            .into_iter()
            .map(|row| map_admin_user_device_profile_item(row, token_map))
            .collect::<Vec<_>>(),
        total: result.total,
        page: result.page,
        page_size: result.page_size,
    }
}

async fn query_admin_user_devices_from_account_baseline(
    messaging_service: &IntegratedMessagingService,
    filter: AdminUserDeviceListFilter,
) -> Result<crate::repository::PagedResult<AdminUserDeviceItem>, AdminUserDeviceListError> {
    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();

    let (users, base_total) = if let Some(user_id) = filter.user_id {
        match user_repo.find_by_id(user_id).await {
            Ok(Some(profile))
                if filter.tenant_id.is_none() || Some(profile.tenant_id) == filter.tenant_id =>
            {
                (vec![profile], 1)
            }
            Ok(Some(_)) | Ok(None) => (Vec::new(), 0),
            Err(err) => return Err(AdminUserDeviceListError::Repository(err)),
        }
    } else {
        let user_filter = UserFilter {
            tenant_id: filter.tenant_id,
            search: filter.q.clone(),
            ..UserFilter::default()
        };
        match user_repo.list(user_filter, filter.pagination.clone()).await {
            Ok(result) => (result.items, result.total),
            Err(err) => return Err(AdminUserDeviceListError::Repository(err)),
        }
    };

    let mut items = Vec::new();
    for profile in users {
        let mut token_devices = query_device_push_tokens(messaging_service, &profile, filter.app_id)
            .await
            .map_err(AdminUserDeviceListError::Repository)?;
        if token_devices.is_empty() && filter.app_id.is_none() {
            items.push(map_admin_user_device_baseline_item(profile));
        } else {
            items.append(&mut token_devices);
        }
    }
    let total = base_total.max(items.len() as i64);

    Ok(crate::repository::PagedResult::new(
        items,
        total,
        &filter.pagination,
    ))
}

/// DELETE /api/v1/admin/users/devices/{app_id}/{user_id}/{device_id}
#[delete("/api/v1/admin/users/devices/{app_id}/{user_id}/{device_id}")]
pub async fn revoke_admin_user_device_token(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<(i64, i64, i64)>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let (app_id, target_user_id, device_id) = path.into_inner();
    if app_id <= 0 || target_user_id <= 0 || device_id <= 0 {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({
                "detail": "app_id, user_id and device_id must be positive",
            }))
            .to_response(code.http_status());
    }

    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let target_user = match user_repo.find_by_id(target_user_id).await {
        Ok(Some(profile)) => profile,
        Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "user not found" }))
                .to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    if user.tenant_id != uuid::Uuid::nil() && target_user.tenant_id != user.tenant_id {
        let code = ErrorCode::PermissionDenied;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "user is not in current tenant" }))
            .to_response(code.http_status());
    }
    if user.tenant_id != uuid::Uuid::nil() {
        match tenant_can_access_app_id(messaging_service.get_ref(), user.tenant_id, app_id).await {
            Ok(true) => {}
            Ok(false) => {
                let code = ErrorCode::PermissionDenied;
                let msg = i18n.error(&locale, code.i18n_key());
                return ErrorResponse::new(code, msg)
                    .with_details(json!({ "detail": "app_id is not mapped to current tenant" }))
                    .to_response(code.http_status());
            }
            Err(err) => return repository_error_response(&i18n, &locale, err),
        }
    }

    let deleted = match delete_device_push_token(
        messaging_service.get_ref(),
        target_user.tenant_id,
        app_id,
        target_user_id,
        device_id,
    )
    .await
    {
        Ok(value) => value,
        Err(err) => {
            let code = ErrorCode::General;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": err }))
                .to_response(code.http_status());
        }
    };
    #[cfg(feature = "diesel-backend")]
    {
        if let Some(pool) = messaging_service
            .repository_manager()
            .database_manager()
            .diesel_pool()
            .cloned()
        {
            if let Err(err) =
                mark_admin_user_device_push_revoked(pool, app_id, target_user_id, device_id).await
            {
                log::warn!("mark admin user device push revoked failed: {}", err);
            }
        }
    }

    let mut audit_logged = false;
    if let Some(audit) = audit_manager {
        let log = AuditLog::new(
            user.tenant_id,
            user.user_id,
            AuditAction::Delete,
            "user_device_push_token".to_string(),
            Some(format!("{app_id}:{target_user_id}:{device_id}")),
        )
        .with_details(json!({
            "app_id": app_id,
            "user_id": target_user_id,
            "device_id": device_id,
            "deleted": deleted,
            "path": req.path(),
        }));
        audit.log(log).await;
        audit_logged = true;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminUserDeviceRevokeResult {
            app_id,
            audit_logged,
            deleted,
            device_id,
            source: "device_push_token_records".to_string(),
            user_id: target_user_id,
        },
    ))
}

fn admin_user_devices_create_sql() -> &'static str {
    #[cfg(feature = "diesel-backend")]
    {
        return "CREATE TABLE IF NOT EXISTS admin_user_devices (\
            app_id BIGINT NOT NULL,\
            user_id BIGINT NOT NULL,\
            tenant_id UUID NOT NULL,\
            device_id BIGINT NOT NULL,\
            platform VARCHAR(64) NOT NULL,\
            status VARCHAR(32) NOT NULL DEFAULT 'active',\
            first_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            last_seen_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            last_ip VARCHAR(128) NULL,\
            user_agent TEXT NULL,\
            capabilities TEXT NOT NULL DEFAULT '{}',\
            revoked_at TIMESTAMPTZ NULL,\
            created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),\
            PRIMARY KEY (app_id, user_id, device_id)\
        )";
    }
    #[allow(unreachable_code)]
    ""
}

#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
#[derive(Debug)]
struct AdminUserDeviceProfileSqlRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    app_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    user_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    tenant_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    username: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::BigInt))]
    device_id: i64,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    platform: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    status: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    first_seen_at: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    last_seen_at: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    last_ip: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    user_agent: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Text))]
    capabilities: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>))]
    revoked_at: Option<String>,
}

#[cfg(feature = "diesel-backend")]
async fn query_admin_user_device_profiles(
    pool: DbPool,
    tenant_id: Option<uuid::Uuid>,
    user_id: Option<i64>,
    app_id: Option<i64>,
    q: Option<String>,
    pagination: Pagination,
) -> Result<crate::repository::PagedResult<AdminUserDeviceProfileRow>, String> {
    tokio::task::spawn_blocking(move || {
        use diesel::prelude::*;

        let mut conn = pool.get().map_err(|err| err.to_string())?;
        diesel::sql_query(admin_user_devices_create_sql())
            .execute(&mut conn)
            .map_err(|err| err.to_string())?;

        let rows = diesel::sql_query(
            "SELECT d.app_id AS app_id,\
                d.user_id AS user_id,\
                CAST(d.tenant_id AS TEXT) AS tenant_id,\
                u.username AS username,\
                d.device_id AS device_id,\
                d.platform AS platform,\
                d.status AS status,\
                CAST(d.first_seen_at AS TEXT) AS first_seen_at,\
                CAST(d.last_seen_at AS TEXT) AS last_seen_at,\
                d.last_ip AS last_ip,\
                d.user_agent AS user_agent,\
                d.capabilities AS capabilities,\
                CAST(d.revoked_at AS TEXT) AS revoked_at \
             FROM admin_user_devices d \
             INNER JOIN users u ON u.id = d.user_id \
             ORDER BY d.last_seen_at DESC",
        )
        .load::<AdminUserDeviceProfileSqlRow>(&mut conn)
        .map_err(|err| err.to_string())?;

        let mut items = rows
            .into_iter()
            .filter_map(|row| admin_user_device_profile_from_sql(row).ok())
            .collect::<Vec<_>>();
        if let Some(tenant_id) = tenant_id {
            items.retain(|item| item.tenant_id == tenant_id);
        }
        if let Some(user_id) = user_id {
            items.retain(|item| item.user_id == user_id);
        }
        if let Some(app_id) = app_id {
            items.retain(|item| item.app_id == app_id);
        }
        if let Some(q) = q {
            let keyword = q.to_ascii_lowercase();
            items.retain(|item| {
                item.username.to_ascii_lowercase().contains(&keyword)
                    || item.user_id.to_string().contains(&keyword)
                    || item.device_id.to_string().contains(&keyword)
                    || item
                        .device_model
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&keyword)
                    || item
                        .system_version
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&keyword)
                    || item
                        .app_version
                        .as_deref()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .contains(&keyword)
                    || item.platform.to_ascii_lowercase().contains(&keyword)
                    || item.status.to_ascii_lowercase().contains(&keyword)
            });
        }

        let page = pagination.page.max(1);
        let page_size = pagination.page_size.max(1);
        let offset = ((page - 1) * page_size) as usize;
        let total = items.len() as i64;
        let page_items = items
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect();
        Ok(crate::repository::PagedResult {
            items: page_items,
            total,
            page,
            page_size,
        })
    })
    .await
    .map_err(|err| err.to_string())?
}

#[cfg(feature = "diesel-backend")]
async fn mark_admin_user_device_push_revoked(
    pool: DbPool,
    app_id: i64,
    user_id: i64,
    device_id: i64,
) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        use diesel::prelude::*;
        use diesel::sql_types::BigInt;

        let mut conn = pool.get().map_err(|err| err.to_string())?;
        diesel::sql_query(admin_user_devices_create_sql())
            .execute(&mut conn)
            .map_err(|err| err.to_string())?;
        #[cfg(feature = "diesel-backend")]
        {
            let affected = diesel::sql_query(
                "UPDATE admin_user_devices \
                 SET status = 'revoked', revoked_at = NOW(), updated_at = NOW() \
                 WHERE app_id = $1 AND user_id = $2 AND device_id = $3",
            )
            .bind::<BigInt, _>(app_id)
            .bind::<BigInt, _>(user_id)
            .bind::<BigInt, _>(device_id)
            .execute(&mut conn)
            .map_err(|err| err.to_string())?;
            return Ok(affected > 0);
        }
        #[allow(unreachable_code)]
        Ok(false)
    })
    .await
    .map_err(|err| err.to_string())?
}

fn admin_user_device_profile_from_sql(
    row: AdminUserDeviceProfileSqlRow,
) -> Result<AdminUserDeviceProfileRow, String> {
    Ok(AdminUserDeviceProfileRow {
        device_model: device_capability_text(&row.capabilities, "device_model"),
        system_version: device_capability_text(&row.capabilities, "system_version"),
        app_version: device_capability_text(&row.capabilities, "app_version"),
        app_id: row.app_id,
        user_id: row.user_id,
        tenant_id: uuid::Uuid::parse_str(&row.tenant_id).map_err(|err| err.to_string())?,
        username: row.username,
        device_id: row.device_id,
        platform: row.platform,
        status: row.status,
        first_seen_at: parse_admin_device_profile_time(&row.first_seen_at)?,
        last_seen_at: parse_admin_device_profile_time(&row.last_seen_at)?,
        last_ip: row.last_ip,
        user_agent: row.user_agent,
        revoked_at: row
            .revoked_at
            .as_deref()
            .map(parse_admin_device_profile_time)
            .transpose()?,
    })
}

fn parse_admin_device_profile_time(value: &str) -> Result<chrono::DateTime<chrono::Utc>, String> {
    chrono::DateTime::parse_from_rfc3339(value)
        .map(|dt| dt.with_timezone(&chrono::Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S%.f")
                .map(|dt| dt.and_utc())
        })
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%d %H:%M:%S").map(|dt| dt.and_utc())
        })
        .map_err(|err| err.to_string())
}

fn map_admin_user_device_profile_item(
    row: AdminUserDeviceProfileRow,
    token_map: &std::collections::HashMap<(i64, i64, i64), i64>,
) -> AdminUserDeviceItem {
    let token_registered_at = token_map
        .get(&(row.app_id, row.user_id, row.device_id))
        .copied();
    AdminUserDeviceItem {
        app_id: Some(row.app_id),
        user_id: row.user_id,
        tenant_id: row.tenant_id,
        username: row.username,
        device_id: Some(row.device_id),
        device_model: row.device_model,
        system_version: row.system_version,
        app_version: row.app_version,
        platform: row.platform,
        status: row.status,
        first_seen_at: Some(row.first_seen_at),
        last_ip: row.last_ip,
        profile_source: "admin_user_devices".to_string(),
        push_registered: token_registered_at.is_some(),
        revoked_at: row.revoked_at,
        token_registered_at,
        user_agent: row.user_agent,
        last_seen_at: row.last_seen_at,
        source: if token_registered_at.is_some() {
            "admin_user_devices,device_push_token_records".to_string()
        } else {
            "admin_user_devices".to_string()
        },
    }
}

fn device_capability_text(capabilities: &str, key: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(capabilities)
        .ok()
        .and_then(|value| {
            value
                .get(key)
                .and_then(|item| item.as_str())
                .map(str::trim)
                .map(str::to_string)
        })
        .filter(|value| !value.is_empty())
}

/// GET /api/v1/admin/users/{id}
#[get("/api/v1/admin/users/{id}")]
pub async fn get_admin_user_profile(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let user_id = path.into_inner();
    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let contact_repo = messaging_service
        .repository_manager()
        .database_manager()
        .contact_repository();

    match user_repo.find_by_id(user_id).await {
        Ok(Some(profile))
            if user.tenant_id == uuid::Uuid::nil() || profile.tenant_id == user.tenant_id =>
        {
            let protocol_user_id =
                match resolve_profile_protocol_user_id(messaging_service.get_ref(), profile.id)
                    .await
                {
                    Ok(value) => value,
                    Err(err) => return repository_error_response(&i18n, &locale, err),
                };
            let metadata =
                match load_profile_metadata(contact_repo.as_ref(), protocol_user_id).await {
                    Ok(value) => value,
                    Err(err) => return repository_error_response(&i18n, &locale, err),
                };
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                map_admin_user_profile(profile, metadata),
            ))
        }
        Ok(Some(_)) | Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            ErrorResponse::new(code, msg).to_response(code.http_status())
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// PUT /api/v1/admin/users/{id}
#[put("/api/v1/admin/users/{id}")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn update_admin_user_profile(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    body: web::Json<AdminUserProfileUpdateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let target_user_id = path.into_inner();
    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();
    let contact_repo = messaging_service
        .repository_manager()
        .database_manager()
        .contact_repository();

    let existing_profile = match user_repo.find_by_id(target_user_id).await {
        Ok(Some(profile))
            if user.tenant_id == uuid::Uuid::nil() || profile.tenant_id == user.tenant_id =>
        {
            profile
        }
        Ok(Some(_)) | Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };
    let protocol_user_id =
        match resolve_profile_protocol_user_id(messaging_service.get_ref(), existing_profile.id)
            .await
        {
            Ok(value) => value,
            Err(err) => return repository_error_response(&i18n, &locale, err),
        };
    let mut existing_metadata =
        match load_profile_metadata(contact_repo.as_ref(), protocol_user_id).await {
            Ok(value) => value,
            Err(err) => return repository_error_response(&i18n, &locale, err),
        };
    let metadata_before = existing_metadata.clone();

    let update = UpdateUserEntity {
        email: normalize_optional_text(body.email.clone()),
        real_name: normalize_optional_text(body.nickname.clone()),
        avatar: normalize_optional_text(body.avatar.clone()),
        phone: normalize_optional_text(body.phone.clone()),
        is_active: body.is_active,
        password_hash: None,
    };
    if let Some(gender) = body.gender.clone() {
        existing_metadata.gender = normalize_optional_text(Some(gender));
    }
    if let Some(region) = body.region.clone() {
        existing_metadata.region = normalize_optional_text(Some(region));
    }
    if let Some(age) = body.age {
        if age < 0 {
            let code = ErrorCode::InvalidParams;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg)
                .with_details(json!({ "detail": "age must be non-negative" }))
                .to_response(code.http_status());
        }
        existing_metadata.age = if age == 0 { None } else { Some(age) };
    }

    match user_repo.update(target_user_id, update).await {
        Ok(updated) => {
            if let Err(err) =
                save_profile_metadata(contact_repo.as_ref(), protocol_user_id, &existing_metadata)
                    .await
            {
                return repository_error_response(&i18n, &locale, err);
            }
            if let Some(audit) = audit_manager {
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "admin_user_profile",
                        &target_user_id.to_string(),
                        json!({
                            "path": req.path(),
                            "target_user_id": target_user_id,
                            "before": {
                                "email": existing_profile.email,
                                "nickname": existing_profile.real_name,
                                "avatar": existing_profile.avatar,
                                "gender": metadata_before.gender,
                                "age": metadata_before.age,
                                "region": metadata_before.region,
                                "phone": existing_profile.phone,
                                "is_active": existing_profile.is_active,
                            },
                            "after": {
                                "email": updated.email,
                                "nickname": updated.real_name,
                                "avatar": updated.avatar,
                                "gender": existing_metadata.gender,
                                "age": existing_metadata.age,
                                "region": existing_metadata.region,
                                "phone": updated.phone,
                                "is_active": updated.is_active,
                            }
                        }),
                    )
                    .await;
            }
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                map_admin_user_profile(updated, existing_metadata),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// DELETE /api/v1/admin/users/{id}
#[delete("/api/v1/admin/users/{id}")]
pub async fn delete_admin_user_profile(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let target_user_id = path.into_inner();
    let user_repo = messaging_service
        .repository_manager()
        .database_manager()
        .user_repository();

    let existing_profile = match user_repo.find_by_id(target_user_id).await {
        Ok(Some(profile))
            if user.tenant_id == uuid::Uuid::nil() || profile.tenant_id == user.tenant_id =>
        {
            profile
        }
        Ok(Some(_)) | Ok(None) => {
            let code = ErrorCode::ResourceNotFound;
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
        Err(err) => return repository_error_response(&i18n, &locale, err),
    };

    match user_repo.soft_delete(target_user_id).await {
        Ok(()) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_delete(
                        user.tenant_id,
                        user.user_id,
                        "admin_user_profile",
                        &target_user_id.to_string(),
                    )
                    .await;
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "admin_user_profile",
                        &format!("{}:delete", target_user_id),
                        json!({
                            "path": req.path(),
                            "action": "delete",
                            "target_user_id": target_user_id,
                            "username": existing_profile.username,
                            "email": existing_profile.email,
                        }),
                    )
                    .await;
            }
            HttpResponse::Ok().json(SuccessResponse::<()>::ok("success".to_string()))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

#[cfg(test)]
mod admin_user_device_tests {
    use super::*;

    #[test]
    fn admin_user_device_read_model_mapping_preserves_page_and_token_metadata() {
        let tenant_id = uuid::Uuid::new_v4();
        let now = Utc::now();
        let result = crate::repository::PagedResult {
            items: vec![AdminUserDeviceProfileRow {
                app_id: 100,
                user_id: 200,
                tenant_id,
                username: "alice".to_string(),
                device_id: 300,
                device_model: Some("iPhone".to_string()),
                system_version: Some("iOS 18.1".to_string()),
                app_version: Some("1.2.3".to_string()),
                platform: "ios".to_string(),
                status: "active".to_string(),
                first_seen_at: now,
                last_seen_at: now,
                last_ip: Some("127.0.0.1".to_string()),
                user_agent: Some("uak-sdk".to_string()),
                revoked_at: None,
            }],
            total: 9,
            page: 2,
            page_size: 1,
        };
        let token_map = std::collections::HashMap::from([((100, 200, 300), 1_719_000_000)]);

        let mapped = map_admin_user_device_profile_result(result, &token_map);

        assert_eq!(mapped.total, 9);
        assert_eq!(mapped.page, 2);
        assert_eq!(mapped.page_size, 1);
        assert_eq!(mapped.items.len(), 1);
        let item = &mapped.items[0];
        assert_eq!(item.app_id, Some(100));
        assert_eq!(item.user_id, 200);
        assert_eq!(item.tenant_id, tenant_id);
        assert_eq!(item.device_id, Some(300));
        assert_eq!(item.device_model.as_deref(), Some("iPhone"));
        assert_eq!(item.system_version.as_deref(), Some("iOS 18.1"));
        assert_eq!(item.app_version.as_deref(), Some("1.2.3"));
        assert!(item.push_registered);
        assert_eq!(item.token_registered_at, Some(1_719_000_000));
        assert_eq!(item.profile_source, "admin_user_devices");
        assert_eq!(item.source, "admin_user_devices,device_push_token_records");
    }
}
