/// GET /api/v1/admin/moderation/keywords
#[get("/api/v1/admin/moderation/keywords")]
pub async fn list_admin_moderation_keywords(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    match repo.list_by_tenant(user.tenant_id).await {
        Ok(items) => {
            if items.is_empty() {
                let env_keywords = std::env::var("MODERATION_KEYWORDS")
                    .ok()
                    .map(|value| {
                        value
                            .split(',')
                            .map(str::trim)
                            .filter(|item| !item.is_empty())
                            .map(|item| item.to_ascii_lowercase())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                if !env_keywords.is_empty() {
                    return HttpResponse::Ok().json(SuccessResponse::with_data(
                        "success".to_string(),
                        json!({
                            "keywords": env_keywords,
                            "items": [],
                            "source": "env:MODERATION_KEYWORDS"
                        }),
                    ));
                }
            }

            let keywords = items
                .iter()
                .filter(|item| item.enabled)
                .map(|item| item.keyword.clone())
                .collect::<Vec<_>>();
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({
                    "keywords": keywords,
                    "items": items,
                    "source": "repository:moderation_keywords"
                }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// POST /api/v1/admin/moderation/keywords
#[post("/api/v1/admin/moderation/keywords")]
pub async fn create_admin_moderation_keyword(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    body: web::Json<AdminModerationKeywordCreateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    match repo
        .create(NewModerationKeywordEntity {
            tenant_id: user.tenant_id,
            keyword: body.keyword.clone(),
        })
        .await
    {
        Ok(item) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_create(
                        user.tenant_id,
                        user.user_id,
                        "moderation_keyword",
                        &item.id.to_string(),
                        json!({
                            "keyword": item.keyword,
                            "enabled": item.enabled,
                            "version": item.version,
                        }),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({ "item": item }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// PUT /api/v1/admin/moderation/keywords/{id}
#[put("/api/v1/admin/moderation/keywords/{id}")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn update_admin_moderation_keyword(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    body: web::Json<AdminModerationKeywordUpdateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let id = path.into_inner();
    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    match repo
        .update(
            user.tenant_id,
            id,
            UpdateModerationKeywordEntity {
                keyword: body.keyword.clone(),
                enabled: body.enabled,
            },
        )
        .await
    {
        Ok(item) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "moderation_keyword",
                        &item.id.to_string(),
                        json!({
                            "keyword": item.keyword,
                            "enabled": item.enabled,
                            "version": item.version,
                        }),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({ "item": item }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// DELETE /api/v1/admin/moderation/keywords/{id}
#[delete("/api/v1/admin/moderation/keywords/{id}")]
pub async fn delete_admin_moderation_keyword(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let id = path.into_inner();
    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    match repo.delete(user.tenant_id, id).await {
        Ok(()) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_delete(
                        user.tenant_id,
                        user.user_id,
                        "moderation_keyword",
                        &id.to_string(),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({ "id": id }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// POST /api/v1/admin/moderation/keywords/batch-update
#[post("/api/v1/admin/moderation/keywords/batch-update")]
pub async fn batch_update_admin_moderation_keywords(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    body: web::Json<AdminModerationKeywordBatchUpdateBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let payload = body.into_inner();
    let ids = normalize_positive_ids(payload.ids);
    if ids.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "ids must contain at least one positive integer" }))
            .to_response(code.http_status());
    }

    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    let mut updated = Vec::new();
    let mut not_found = Vec::new();
    let mut failed = Vec::new();
    let mut failed_details = Vec::new();

    for id in ids {
        match repo
            .update(
                user.tenant_id,
                id,
                UpdateModerationKeywordEntity {
                    keyword: None,
                    enabled: Some(payload.enabled),
                },
            )
            .await
        {
            Ok(item) => updated.push(item.id),
            Err(RepositoryError::NotFound(_)) => not_found.push(id),
            Err(err) => {
                log::error!("batch update moderation keyword {} failed: {}", id, err);
                failed.push(id);
                failed_details.push(AdminModerationKeywordBatchFailureDetail {
                    id,
                    reason: err.to_string(),
                });
            }
        }
    }

    if let Some(audit) = audit_manager {
        audit
            .log_update(
                user.tenant_id,
                user.user_id,
                "moderation_keyword_batch",
                "batch-update",
                json!({
                    "path": req.path(),
                    "enabled": payload.enabled,
                    "updated_count": updated.len(),
                    "not_found_count": not_found.len(),
                    "failed_count": failed.len(),
                    "updated_ids": updated,
                    "not_found_ids": not_found,
                    "failed_ids": failed,
                    "failed_details": failed_details,
                }),
            )
            .await;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminModerationKeywordBatchResult {
            updated,
            not_found,
            failed,
            failed_details,
        },
    ))
}

/// POST /api/v1/admin/moderation/keywords/batch-delete
#[post("/api/v1/admin/moderation/keywords/batch-delete")]
pub async fn batch_delete_admin_moderation_keywords(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    body: web::Json<AdminModerationKeywordBatchDeleteBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let ids = normalize_positive_ids(body.into_inner().ids);
    if ids.is_empty() {
        let code = ErrorCode::InvalidParams;
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg)
            .with_details(json!({ "detail": "ids must contain at least one positive integer" }))
            .to_response(code.http_status());
    }

    let repo = messaging_service
        .repository_manager()
        .database_manager()
        .moderation_keyword_repository();

    let mut updated = Vec::new();
    let mut not_found = Vec::new();
    let mut failed = Vec::new();
    let mut failed_details = Vec::new();

    for id in ids {
        match repo.delete(user.tenant_id, id).await {
            Ok(()) => updated.push(id),
            Err(RepositoryError::NotFound(_)) => not_found.push(id),
            Err(err) => {
                log::error!("batch delete moderation keyword {} failed: {}", id, err);
                failed.push(id);
                failed_details.push(AdminModerationKeywordBatchFailureDetail {
                    id,
                    reason: err.to_string(),
                });
            }
        }
    }

    if let Some(audit) = audit_manager {
        audit
            .log_delete(
                user.tenant_id,
                user.user_id,
                "moderation_keyword_batch",
                "batch-delete",
            )
            .await;
        audit
            .log_update(
                user.tenant_id,
                user.user_id,
                "moderation_keyword_batch",
                "batch-delete-summary",
                json!({
                    "path": req.path(),
                    "deleted_count": updated.len(),
                    "not_found_count": not_found.len(),
                    "failed_count": failed.len(),
                    "deleted_ids": updated,
                    "not_found_ids": not_found,
                    "failed_ids": failed,
                    "failed_details": failed_details,
                }),
            )
            .await;
    }

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        AdminModerationKeywordBatchResult {
            updated,
            not_found,
            failed,
            failed_details,
        },
    ))
}

