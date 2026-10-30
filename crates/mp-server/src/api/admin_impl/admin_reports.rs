/// GET /api/v1/admin/reports
#[get("/api/v1/admin/reports")]
pub async fn list_admin_reports(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    query: web::Query<AdminReportQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let app_id = match required_report_app_id(query.app_id) {
        Ok(app_id) => app_id,
        Err(response) => return *response,
    };
    if let Some(response) =
        validate_tenant_report_app_scope(messaging_service.get_ref(), &i18n, &locale, &user, app_id)
            .await
    {
        return response;
    }
    let pagination = normalize_pagination(query.page, query.page_size);
    let filter = build_admin_report_filter(&query, app_id);

    let report_repo = messaging_service
        .repository_manager()
        .database_manager()
        .report_repository();

    match report_repo.search(user.tenant_id, filter, pagination).await {
        Ok(result) => {
            let items = result
                .items
                .into_iter()
                .map(map_admin_report_item)
                .collect::<Vec<_>>();
            HttpResponse::Ok().json(PagedResponse::new(
                "success".to_string(),
                items,
                result.page as i32,
                result.page_size as i32,
                result.total,
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// GET /api/v1/admin/reports/export
#[get("/api/v1/admin/reports/export")]
pub async fn export_admin_reports_csv(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    query: web::Query<AdminReportQuery>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    let locale = get_locale(&req);
    let app_id = match required_report_app_id(query.app_id) {
        Ok(app_id) => app_id,
        Err(response) => return *response,
    };
    if let Some(response) =
        validate_tenant_report_app_scope(messaging_service.get_ref(), &i18n, &locale, &user, app_id)
            .await
    {
        return response;
    }
    let page = query.page.unwrap_or(1).max(1);
    let page_size = query.page_size.unwrap_or(1000).clamp(1, 2000);
    let pagination = Pagination::new(page, page_size);
    let pagination_page = pagination.page;
    let pagination_page_size = pagination.page_size;
    let pagination_offset = pagination.offset();
    let filter = build_admin_report_filter(&query, app_id);

    let report_repo = messaging_service
        .repository_manager()
        .database_manager()
        .report_repository();

    match report_repo.search(user.tenant_id, filter, pagination).await {
        Ok(result) => {
            let exported = result.items.len();
            let truncated = (pagination_offset as i64 + exported as i64) < result.total;
            let filename = format!(
                "admin_reports_{}_p{}_s{}.csv",
                Utc::now().format("%Y%m%d_%H%M%S"),
                pagination_page,
                pagination_page_size
            );
            let content = build_admin_reports_csv(&result.items);
            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({
                    "filename": filename,
                    "content": content,
                    "exported": exported,
                    "truncated": truncated,
                    "total": result.total,
                    "page": pagination_page,
                    "page_size": pagination_page_size,
                }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// POST /api/v1/admin/reports/{id}/resolve
#[post("/api/v1/admin/reports/{id}/resolve")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_admin_report(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    body: web::Json<AdminReportActionBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let report_id = path.into_inner();
    let app_id = match positive_report_app_id(body.app_id) {
        Ok(app_id) => app_id,
        Err(response) => return *response,
    };
    if let Some(response) =
        validate_tenant_report_app_scope(messaging_service.get_ref(), &i18n, &locale, &user, app_id)
            .await
    {
        return response;
    }
    let report_repo = messaging_service
        .repository_manager()
        .database_manager()
        .report_repository();

    match report_repo
        .update_status(
            user.tenant_id,
            app_id,
            report_id,
            ReportStatus::Resolved,
            Some(user.user_id.to_string()),
            body.reason.clone(),
        )
        .await
    {
        Ok(report) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "report",
                        &report_id.to_string(),
                        json!({
                            "status": "resolved",
                            "reason": body.reason,
                            "path": req.path(),
                        }),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({
                    "id": report.id,
                    "status": report.status.to_string(),
                }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

/// POST /api/v1/admin/reports/{id}/reject
#[post("/api/v1/admin/reports/{id}/reject")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn reject_admin_report(
    req: HttpRequest,
    messaging_service: web::Data<Arc<IntegratedMessagingService>>,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    path: web::Path<i64>,
    body: web::Json<AdminReportActionBody>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let report_id = path.into_inner();
    let app_id = match positive_report_app_id(body.app_id) {
        Ok(app_id) => app_id,
        Err(response) => return *response,
    };
    if let Some(response) =
        validate_tenant_report_app_scope(messaging_service.get_ref(), &i18n, &locale, &user, app_id)
            .await
    {
        return response;
    }
    let report_repo = messaging_service
        .repository_manager()
        .database_manager()
        .report_repository();

    match report_repo
        .update_status(
            user.tenant_id,
            app_id,
            report_id,
            ReportStatus::Rejected,
            Some(user.user_id.to_string()),
            body.reason.clone(),
        )
        .await
    {
        Ok(report) => {
            if let Some(audit) = audit_manager {
                audit
                    .log_update(
                        user.tenant_id,
                        user.user_id,
                        "report",
                        &report_id.to_string(),
                        json!({
                            "status": "rejected",
                            "reason": body.reason,
                            "path": req.path(),
                        }),
                    )
                    .await;
            }

            HttpResponse::Ok().json(SuccessResponse::with_data(
                "success".to_string(),
                json!({
                    "id": report.id,
                    "status": report.status.to_string(),
                }),
            ))
        }
        Err(err) => repository_error_response(&i18n, &locale, err),
    }
}

fn positive_report_app_id(app_id: i64) -> Result<i64, Box<HttpResponse>> {
    (app_id > 0).then_some(app_id).ok_or_else(|| {
        Box::new(HttpResponse::BadRequest().json(serde_json::json!({
            "status": "error",
            "message": "app_id must be positive",
        })))
    })
}

fn required_report_app_id(app_id: Option<i64>) -> Result<i64, Box<HttpResponse>> {
    app_id.filter(|app_id| *app_id > 0).ok_or_else(|| {
        Box::new(HttpResponse::BadRequest().json(serde_json::json!({
            "status": "error",
            "message": "app_id must be positive",
        })))
    })
}

async fn validate_tenant_report_app_scope(
    messaging_service: &IntegratedMessagingService,
    i18n: &I18n,
    locale: &str,
    user: &AuthenticatedUser,
    app_id: i64,
) -> Option<HttpResponse> {
    if user.tenant_id == uuid::Uuid::nil() {
        return None;
    }

    match tenant_can_access_app_id(messaging_service, user.tenant_id, app_id).await {
        Ok(true) => None,
        Ok(false) => {
            let code = ErrorCode::PermissionDenied;
            Some(
                ErrorResponse::new(code, i18n.error(locale, code.i18n_key()))
                    .with_details(json!({
                        "detail": "app_id is not mapped to current tenant",
                    }))
                    .to_response(code.http_status()),
            )
        }
        Err(err) => Some(repository_error_response(i18n, locale, err)),
    }
}

fn build_admin_report_filter(
    query: &AdminReportQuery,
    app_id: i64,
) -> crate::repository::chat_channel_entities::ReportFilter {
    crate::repository::chat_channel_entities::ReportFilter {
        app_id: Some(app_id),
        status: query.status,
        target_type: query.target_type.clone(),
        reporter_user_id: query.reporter_user_id,
    }
}

#[cfg(test)]
mod admin_report_scope_tests {
    use super::*;

    #[test]
    fn report_queries_require_a_positive_app_scope() {
        assert!(required_report_app_id(None).is_err());
        assert!(required_report_app_id(Some(0)).is_err());
        assert!(required_report_app_id(Some(-7)).is_err());
        assert_eq!(required_report_app_id(Some(17)).unwrap(), 17);
    }

    #[test]
    fn report_filter_cannot_drop_the_verified_app_scope() {
        let query = AdminReportQuery {
            app_id: None,
            status: Some(ReportStatus::Open),
            target_type: Some("message".to_owned()),
            reporter_user_id: Some(42),
            page: None,
            page_size: None,
        };

        let filter = build_admin_report_filter(&query, 17);
        assert_eq!(filter.app_id, Some(17));
        assert_eq!(filter.status, Some(ReportStatus::Open));
    }
}

fn build_admin_reports_csv(
    items: &[crate::repository::chat_channel_entities::ReportEntity],
) -> String {
    let mut rows = Vec::with_capacity(items.len() + 1);
    rows.push(
        "id,status,target_type,target_id,reporter_user_id,reason,reviewed_by,review_reason,created_at,reviewed_at,details"
            .to_string(),
    );
    for report in items {
        let row = [
            report.id.to_string(),
            report.status.to_string(),
            report.target_type.clone(),
            report.target_id.clone().unwrap_or_default(),
            report
                .reporter_user_id
                .map(|value| value.to_string())
                .unwrap_or_default(),
            report.reason.clone().unwrap_or_default(),
            report.reviewed_by.clone().unwrap_or_default(),
            report.review_reason.clone().unwrap_or_default(),
            report.created_at.to_rfc3339(),
            report
                .reviewed_at
                .map(|value| value.to_rfc3339())
                .unwrap_or_default(),
            report
                .details
                .as_ref()
                .map(|value| value.to_string())
                .unwrap_or_default(),
        ]
        .into_iter()
        .map(|value| csv_escape_field(&value))
        .collect::<Vec<_>>()
        .join(",");
        rows.push(row);
    }
    rows.join("\n")
}

