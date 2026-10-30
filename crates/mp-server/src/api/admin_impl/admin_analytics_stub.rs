fn analytics_unavailable(
    req: &HttpRequest,
    i18n: &web::Data<I18n>,
    detail: &str,
) -> HttpResponse {
    let locale = get_locale(req);
    analytics_configuration_error_response(i18n, &locale, detail)
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnalyticsQueryParams {
    pub app_id: Option<i64>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub granularity: Option<String>,
    pub platform_id: Option<String>,
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct AnalyticsExportRequest {
    pub export_type: String,
    pub app_id: Option<i64>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub granularity: Option<String>,
    pub platform_id: Option<String>,
    pub mode: Option<String>,
}

#[get("/api/v1/admin/analytics/platform/overview")]
pub async fn get_admin_analytics_platform_overview(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/platform/tenants")]
pub async fn get_admin_analytics_platform_tenants(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/users/dau")]
pub async fn get_admin_analytics_users_dau(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/users/mau")]
pub async fn get_admin_analytics_users_mau(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/users/trend")]
pub async fn get_admin_analytics_users_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/users/registrations")]
pub async fn get_admin_analytics_users_registrations(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/users/distribution")]
pub async fn get_admin_analytics_users_distribution(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/messages/volume")]
pub async fn get_admin_analytics_messages_volume(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/messages/trend")]
pub async fn get_admin_analytics_messages_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/files/overview")]
pub async fn get_admin_analytics_files_overview(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[get("/api/v1/admin/analytics/files/storage-trend")]
pub async fn get_admin_analytics_files_storage_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _query: web::Query<AnalyticsQueryParams>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}

#[post("/api/v1/admin/analytics/export")]
pub async fn export_admin_analytics_csv(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    _body: web::Json<AnalyticsExportRequest>,
    _user: AuthenticatedUser,
    _permission: Permission,
) -> HttpResponse {
    analytics_unavailable(&req, &i18n, "admin analytics requires diesel-backend feature")
}
