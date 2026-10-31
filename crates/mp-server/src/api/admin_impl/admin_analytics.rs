use chrono::DateTime;
use diesel::dsl::{count_star, sql};
use diesel::prelude::*;
use diesel::sql_query;
use diesel::sql_types::Bool;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::schema::{files, tenants, users};
#[cfg(feature = "im")]
use crate::schema::protocol_messages;

#[cfg(feature = "diesel-backend")]
type AnalyticsDateTime = DateTime<Utc>;

#[cfg(feature = "diesel-backend")]
type AnalyticsBackend = diesel::pg::Pg;

#[derive(QueryableByName)]
struct LabelCountRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    label: String,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    count: i64,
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

#[derive(Debug, Clone, Serialize)]
pub struct AnalyticsPagination {
    pub page: i32,
    pub page_size: i32,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalyticsResponse<T>
where
    T: Serialize,
{
    pub code: i32,
    pub message: String,
    pub data: T,
    pub pagination: Option<AnalyticsPagination>,
}

impl<T> AnalyticsResponse<T>
where
    T: Serialize,
{
    fn ok(data: T) -> Self {
        Self {
            code: 0,
            message: "success".to_string(),
            data,
            pagination: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsTrendPoint {
    date: String,
    value: u64,
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsDistributionItem {
    label: String,
    count: u64,
    percentage: f64,
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsMessageVolume {
    total: u64,
    text_count: u64,
    image_count: u64,
    video_count: u64,
    file_count: u64,
    voice_count: u64,
    location_count: u64,
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsFileOverview {
    total_storage_bytes: u64,
    total_files: u64,
    avg_file_size: u64,
    type_distribution: Vec<AnalyticsDistributionItem>,
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsPlatformOverview {
    total_tenants: u64,
    active_tenants: u64,
    total_users: u64,
    total_messages_today: u64,
    total_storage_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
struct AnalyticsTenantDistribution {
    status_distribution: Vec<AnalyticsDistributionItem>,
    tier_distribution: Vec<AnalyticsDistributionItem>,
}

fn parse_date_or_default(value: Option<&str>, fallback: chrono::NaiveDate) -> chrono::NaiveDate {
    value
        .and_then(|raw| chrono::NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok())
        .unwrap_or(fallback)
}

fn normalize_range(params: &AnalyticsQueryParams) -> (chrono::NaiveDate, chrono::NaiveDate) {
    let today = Utc::now().date_naive();
    let default_start = today - chrono::Duration::days(6);
    let mut start = parse_date_or_default(params.start_date.as_deref(), default_start);
    let mut end = parse_date_or_default(params.end_date.as_deref(), today);
    if start > end {
        std::mem::swap(&mut start, &mut end);
    }
    (start, end)
}

fn start_of_day(value: chrono::NaiveDate) -> DateTime<Utc> {
    value
        .and_hms_opt(0, 0, 0)
        .map(|value| DateTime::from_naive_utc_and_offset(value, Utc))
        .expect("valid day start")
}

fn next_day_start(value: chrono::NaiveDate) -> DateTime<Utc> {
    start_of_day(value + chrono::Duration::days(1))
}

#[cfg(feature = "diesel-backend")]
fn analytics_datetime(value: DateTime<Utc>) -> AnalyticsDateTime {
    value
}


fn normalize_platform_id(params: &AnalyticsQueryParams) -> Option<String> {
    if let Some(platform_id) = params
        .platform_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return Some(platform_id.to_string());
    }
    params.app_id.map(|value| value.to_string())
}

fn resolve_app_id(params: &AnalyticsQueryParams) -> Option<i64> {
    params.app_id.or_else(|| {
        params
            .platform_id
            .as_deref()
            .and_then(|value| value.trim().parse::<i64>().ok())
    })
}

fn run_label_count_query(pool: &DbPool, sql: &str) -> Result<Vec<LabelCountRow>, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    sql_query(sql)
        .load::<LabelCountRow>(&mut conn)
        .map_err(|err| err.to_string())
}

fn to_distribution(rows: Vec<LabelCountRow>) -> Vec<AnalyticsDistributionItem> {
    let total = rows
        .iter()
        .map(|item| item.count.max(0) as u64)
        .sum::<u64>();
    rows.into_iter()
        .map(|item| {
            let count = item.count.max(0) as u64;
            let percentage = if total == 0 {
                0.0
            } else {
                (count as f64) * 100.0 / (total as f64)
            };
            AnalyticsDistributionItem {
                label: item.label,
                count,
                percentage,
            }
        })
        .collect::<Vec<_>>()
}

fn count_tenants(pool: &DbPool) -> Result<u64, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    let total: i64 = tenants::table
        .select(count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;
    Ok(total.max(0) as u64)
}

fn count_active_tenants(pool: &DbPool) -> Result<u64, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    let total: i64 = tenants::table
        .filter(sql::<Bool>("LOWER(COALESCE(status, '')) = 'active'"))
        .select(count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;
    Ok(total.max(0) as u64)
}

#[cfg(feature = "im")]
fn count_messages(
    pool: &DbPool,
    app_id: Option<i64>,
    tenant_id: Option<uuid::Uuid>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    message_type_filter: Option<MessageTypeFilter>,
) -> Result<u64, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    // S4-C11: messages are counted in ab_im.protocol_messages (the legacy `messages` table is dropped); the
    // tenant filter uses the row's own tenant_id (S4-C02) instead of a join through the sender.
    let mut query = protocol_messages::table
        .filter(protocol_messages::created_at.ge(analytics_datetime(start)))
        .filter(protocol_messages::created_at.lt(analytics_datetime(end)))
        .into_boxed::<AnalyticsBackend>();

    if let Some(tenant_id) = tenant_id {
        query = query.filter(protocol_messages::tenant_id.eq(tenant_id));
    }
    if let Some(app_id) = app_id {
        query = query.filter(protocol_messages::app_id.eq(app_id));
    }
    if let Some(message_type_filter) = message_type_filter {
        query = query.filter(sql::<Bool>(message_type_filter.sql_condition()));
    }

    let total: i64 = query
        .select(count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;
    Ok(total.max(0) as u64)
}

/// Without feature `im` there are no IM messages to count.
#[cfg(not(feature = "im"))]
fn count_messages(
    _pool: &DbPool,
    _app_id: Option<i64>,
    _tenant_id: Option<uuid::Uuid>,
    _start: DateTime<Utc>,
    _end: DateTime<Utc>,
    _message_type_filter: Option<MessageTypeFilter>,
) -> Result<u64, String> {
    Ok(0)
}

fn sum_files(
    pool: &DbPool,
    // IM app id; files are scoped by `files.tenant_id` since f2 task 6.15, so it no longer filters files.
    _app_id: Option<i64>,
    tenant_id: Option<uuid::Uuid>,
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
) -> Result<u64, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    let mut query = files::table
        .filter(files::deleted_at.is_null())
        .into_boxed::<AnalyticsBackend>();

    if let Some(tenant_id) = tenant_id {
        query = query.filter(files::tenant_id.eq(tenant_id));
    }
    if let Some(start) = start {
        query = query.filter(files::created_at.ge(analytics_datetime(start)));
    }
    if let Some(end) = end {
        query = query.filter(files::created_at.lt(analytics_datetime(end)));
    }

    let total: Option<i64> = query
        .select(diesel::dsl::sql::<
            diesel::sql_types::Nullable<diesel::sql_types::BigInt>,
        >("COALESCE(SUM(file_size), 0)"))
        .first(&mut conn)
        .map_err(|err| err.to_string())?;
    Ok(total.unwrap_or(0).max(0) as u64)
}

#[derive(Debug, Clone, Copy)]
enum MessageTypeFilter {
    Text,
    Image,
    Video,
    Voice,
    Location,
}

#[cfg(feature = "im")]
impl MessageTypeFilter {
    fn sql_condition(self) -> &'static str {
        match self {
            MessageTypeFilter::Text => "LOWER(message_type) IN ('text','message')",
            MessageTypeFilter::Image => {
                "LOWER(message_type) IN ('image','photo','sticker','gif','animation')"
            }
            MessageTypeFilter::Video => "LOWER(message_type) = 'video'",
            MessageTypeFilter::Voice => "LOWER(message_type) IN ('voice','audio')",
            MessageTypeFilter::Location => "LOWER(message_type) = 'location'",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum FileMimeFilter {
    Image,
    Video,
    Audio,
    Text,
}

impl FileMimeFilter {
    fn sql_condition(self) -> &'static str {
        match self {
            FileMimeFilter::Image => "LOWER(COALESCE(mime_type, '')) LIKE 'image/%'",
            FileMimeFilter::Video => "LOWER(COALESCE(mime_type, '')) LIKE 'video/%'",
            FileMimeFilter::Audio => "LOWER(COALESCE(mime_type, '')) LIKE 'audio/%'",
            FileMimeFilter::Text => "LOWER(COALESCE(mime_type, '')) LIKE 'text/%'",
        }
    }
}

fn count_files(
    pool: &DbPool,
    // IM app id; files are scoped by `files.tenant_id` since f2 task 6.15, so it no longer filters files.
    _app_id: Option<i64>,
    tenant_id: Option<uuid::Uuid>,
    mime_filter: Option<FileMimeFilter>,
) -> Result<u64, String> {
    let mut conn = pool.get().map_err(|err| err.to_string())?;
    let mut query = files::table
        .filter(files::deleted_at.is_null())
        .into_boxed::<AnalyticsBackend>();

    if let Some(tenant_id) = tenant_id {
        query = query.filter(files::tenant_id.eq(tenant_id));
    }
    if let Some(mime_filter) = mime_filter {
        query = query.filter(sql::<Bool>(mime_filter.sql_condition()));
    }

    let total: i64 = query
        .select(count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;
    Ok(total.max(0) as u64)
}

fn ensure_app_id_scope(
    pool: &DbPool,
    user: &AuthenticatedUser,
    app_id: Option<i64>,
) -> Result<(), String> {
    let app_id = match app_id {
        Some(value) => value,
        None => return Ok(()),
    };
    if is_system_admin(user) {
        return Ok(());
    }
    // Tenant ↔ IM app mappings live in ab_im (feature `im`); without IM there is no app scope to check.
    #[cfg(not(feature = "im"))]
    {
        let _ = (pool, app_id);
        Ok(())
    }
    #[cfg(feature = "im")]
    {
    use crate::schema::tenant_app_id_mappings::dsl as mapping;

    let mut conn = pool.get().map_err(|err| err.to_string())?;

    let total_mappings: i64 = mapping::tenant_app_id_mappings
        .filter(mapping::tenant_id.eq(user.tenant_id))
        .select(diesel::dsl::count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;

    if total_mappings == 0 {
        return Ok(());
    }

    let allowed_count: i64 = mapping::tenant_app_id_mappings
        .filter(mapping::tenant_id.eq(user.tenant_id))
        .filter(mapping::app_id.eq(app_id))
        .select(diesel::dsl::count_star())
        .first(&mut conn)
        .map_err(|err| err.to_string())?;

    if allowed_count > 0 {
        Ok(())
    } else {
        Err(format!("app_id {} is out of tenant scope", app_id))
    }
    }
}

fn permission_denied_response(i18n: &I18n, locale: &str, detail: &str) -> HttpResponse {
    ErrorResponse::new(
        ErrorCode::PermissionDenied,
        i18n.error(locale, "permission_denied"),
    )
    .with_details(json!({ "detail": detail }))
    .to_response(StatusCode::FORBIDDEN)
}

fn analytics_query_error_response(i18n: &I18n, locale: &str, detail: &str) -> HttpResponse {
    ErrorResponse::new(ErrorCode::General, i18n.error(locale, "general"))
        .with_details(json!({ "detail": detail }))
        .to_response(StatusCode::INTERNAL_SERVER_ERROR)
}

fn analytics_csv_escape(value: &str) -> String {
    if value.contains(',') || value.contains('\n') || value.contains('\r') || value.contains('"') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

fn analytics_export_rate_limit_store() -> &'static Mutex<HashMap<i64, Vec<i64>>> {
    static STORE: OnceLock<Mutex<HashMap<i64, Vec<i64>>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn check_and_record_export_rate_limit(user_id: i64) -> bool {
    let now = Utc::now().timestamp();
    let window_start = now - 300;
    let store = analytics_export_rate_limit_store();
    let mut guard = match store.lock() {
        Ok(locked) => locked,
        Err(_) => return false,
    };
    let history = guard.entry(user_id).or_insert_with(Vec::new);
    history.retain(|ts| *ts >= window_start);
    if history.len() >= 3 {
        return false;
    }
    history.push(now);
    true
}

fn to_trend_points(stats: &[crate::analytics::DailyActiveStats]) -> Vec<AnalyticsTrendPoint> {
    stats
        .iter()
        .map(|item| AnalyticsTrendPoint {
            date: item.date.to_string(),
            value: item.active_users,
        })
        .collect::<Vec<_>>()
}

fn system_admin_only_response(i18n: &I18n, locale: &str) -> HttpResponse {
    ErrorResponse::new(
        ErrorCode::PermissionDenied,
        i18n.error(locale, "permission_denied"),
    )
    .to_response(StatusCode::FORBIDDEN)
}

fn is_system_admin(user: &AuthenticatedUser) -> bool {
    user.tenant_id == uuid::Uuid::nil()
}

#[get("/api/v1/admin/analytics/platform/overview")]
pub async fn get_admin_analytics_platform_overview(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if !is_system_admin(&user) {
        return system_admin_only_response(&i18n, &locale);
    }

    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let today = Utc::now().date_naive();
    let year = today.year();
    let month = today.month();
    let platform_id = normalize_platform_id(&query);

    let total_users = match analytics
        .get_mau(user.tenant_id, platform_id.as_deref(), year, month)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    let total_messages_today = match analytics
        .get_dau(user.tenant_id, platform_id.as_deref(), today)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    let app_id = resolve_app_id(&query);
    let total_tenants = match count_tenants(&pool) {
        Ok(value) => value,
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };

    let active_tenants = match count_active_tenants(&pool) {
        Ok(value) => value,
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };

    let total_storage_bytes = match sum_files(&pool, app_id, None, None, None) {
        Ok(value) => value,
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };

    let data = AnalyticsPlatformOverview {
        total_tenants,
        active_tenants,
        total_users,
        total_messages_today,
        total_storage_bytes,
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(data))
}

#[get("/api/v1/admin/analytics/platform/tenants")]
pub async fn get_admin_analytics_platform_tenants(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if !is_system_admin(&user) {
        return system_admin_only_response(&i18n, &locale);
    }

    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };

    let status_distribution = match run_label_count_query(
        &pool,
        "SELECT COALESCE(NULLIF(status, ''), 'unknown') AS label, COUNT(*) AS count FROM tenants GROUP BY COALESCE(NULLIF(status, ''), 'unknown')",
    ) {
        Ok(rows) => to_distribution(rows),
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };

    let total_tenants = match count_tenants(&pool) {
        Ok(value) => value,
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };

    let data = AnalyticsTenantDistribution {
        status_distribution,
        tier_distribution: vec![AnalyticsDistributionItem {
            label: "all".to_string(),
            count: total_tenants,
            percentage: if total_tenants == 0 { 0.0 } else { 100.0 },
        }],
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(data))
}

#[get("/api/v1/admin/analytics/users/dau")]
pub async fn get_admin_analytics_users_dau(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let date = parse_date_or_default(query.end_date.as_deref(), Utc::now().date_naive());
    let platform_id = normalize_platform_id(&query);
    let dau = match analytics
        .get_dau(user.tenant_id, platform_id.as_deref(), date)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "date": date,
        "value": dau,
        "mode": query.mode.clone().unwrap_or_else(|| "auto".to_string())
    })))
}

#[get("/api/v1/admin/analytics/users/mau")]
pub async fn get_admin_analytics_users_mau(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let end = parse_date_or_default(query.end_date.as_deref(), Utc::now().date_naive());
    let platform_id = normalize_platform_id(&query);
    let mau = match analytics
        .get_mau(
            user.tenant_id,
            platform_id.as_deref(),
            end.year(),
            end.month(),
        )
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "year": end.year(),
        "month": end.month(),
        "value": mau,
        "mode": query.mode.clone().unwrap_or_else(|| "auto".to_string())
    })))
}

#[get("/api/v1/admin/analytics/users/trend")]
pub async fn get_admin_analytics_users_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let (start, end) = normalize_range(&query);
    let platform_id = normalize_platform_id(&query);
    let trend = match analytics
        .get_dau_trend(user.tenant_id, platform_id.as_deref(), start, end)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "start_date": start,
        "end_date": end,
        "granularity": query.granularity.clone().unwrap_or_else(|| "day".to_string()),
        "items": to_trend_points(&trend)
    })))
}

#[get("/api/v1/admin/analytics/users/registrations")]
pub async fn get_admin_analytics_users_registrations(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let (start, end) = normalize_range(&query);
    let platform_id = normalize_platform_id(&query);
    let registrations = match analytics
        .get_registration_stats(user.tenant_id, platform_id.as_deref(), start, end)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "start_date": start,
        "end_date": end,
        "items": registrations
    })))
}

#[get("/api/v1/admin/analytics/users/distribution")]
pub async fn get_admin_analytics_users_distribution(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let analytics = match analytics {
        Some(service) => service,
        None => {
            return analytics_configuration_error_response(
                &i18n,
                &locale,
                "analytics query service is not configured",
            );
        }
    };

    let date = parse_date_or_default(query.end_date.as_deref(), Utc::now().date_naive());
    let platform_id = normalize_platform_id(&query);
    let dau = match analytics
        .get_dau(user.tenant_id, platform_id.as_deref(), date)
        .await
    {
        Ok(value) => value,
        Err(err) => {
            return analytics_configuration_error_response(&i18n, &locale, &err.to_string());
        }
    };

    let label = platform_id.unwrap_or_else(|| "all".to_string());
    let items = vec![AnalyticsDistributionItem {
        label,
        count: dau,
        percentage: 100.0,
    }];

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({ "items": items })))
}

#[get("/api/v1/admin/analytics/messages/volume")]
pub async fn get_admin_analytics_messages_volume(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let (start, end) = normalize_range(&query);
    let app_id = resolve_app_id(&query);
    let tenant_id = if is_system_admin(&user) {
        None
    } else {
        Some(user.tenant_id)
    };

    let total = match count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        None,
    ) {
        Ok(value) => value,
        Err(err) => return analytics_query_error_response(&i18n, &locale, &err),
    };
    let text_count = count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        Some(MessageTypeFilter::Text),
    )
    .unwrap_or(0);
    let image_count = count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        Some(MessageTypeFilter::Image),
    )
    .unwrap_or(0);
    let video_count = count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        Some(MessageTypeFilter::Video),
    )
    .unwrap_or(0);
    let voice_count = count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        Some(MessageTypeFilter::Voice),
    )
    .unwrap_or(0);
    let location_count = count_messages(
        &pool,
        app_id,
        tenant_id,
        start_of_day(start),
        next_day_start(end),
        Some(MessageTypeFilter::Location),
    )
    .unwrap_or(0);

    let known = text_count
        .saturating_add(image_count)
        .saturating_add(video_count)
        .saturating_add(voice_count)
        .saturating_add(location_count);

    let data = AnalyticsMessageVolume {
        total,
        text_count,
        image_count,
        video_count,
        file_count: total.saturating_sub(known),
        voice_count,
        location_count,
    };
    HttpResponse::Ok().json(AnalyticsResponse::ok(data))
}

#[get("/api/v1/admin/analytics/messages/trend")]
pub async fn get_admin_analytics_messages_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let (start, end) = normalize_range(&query);
    let app_id = resolve_app_id(&query);
    let tenant_id = if is_system_admin(&user) {
        None
    } else {
        Some(user.tenant_id)
    };

    let mut cursor = start;
    let mut items = Vec::new();
    while cursor <= end {
        let next = cursor + chrono::Duration::days(1);
        let value = count_messages(
            &pool,
            app_id,
            tenant_id,
            start_of_day(cursor),
            start_of_day(next),
            None,
        )
        .unwrap_or(0);
        items.push(AnalyticsTrendPoint {
            date: cursor.to_string(),
            value,
        });
        cursor = next;
    }

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "start_date": start,
        "end_date": end,
        "granularity": query.granularity.clone().unwrap_or_else(|| "day".to_string()),
        "items": items
    })))
}

#[get("/api/v1/admin/analytics/files/overview")]
pub async fn get_admin_analytics_files_overview(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let app_id = resolve_app_id(&query);
    let tenant_id = if is_system_admin(&user) {
        None
    } else {
        Some(user.tenant_id)
    };

    let total_files = count_files(&pool, app_id, tenant_id, None).unwrap_or(0);
    let total_storage_bytes = sum_files(&pool, app_id, tenant_id, None, None).unwrap_or(0);
    let avg_file_size = total_storage_bytes.checked_div(total_files).unwrap_or(0);

    let image_count =
        count_files(&pool, app_id, tenant_id, Some(FileMimeFilter::Image)).unwrap_or(0);
    let video_count =
        count_files(&pool, app_id, tenant_id, Some(FileMimeFilter::Video)).unwrap_or(0);
    let audio_count =
        count_files(&pool, app_id, tenant_id, Some(FileMimeFilter::Audio)).unwrap_or(0);
    let text_count = count_files(&pool, app_id, tenant_id, Some(FileMimeFilter::Text)).unwrap_or(0);
    let other_count = total_files
        .saturating_sub(image_count)
        .saturating_sub(video_count)
        .saturating_sub(audio_count)
        .saturating_sub(text_count);

    let distribution_rows = vec![
        LabelCountRow {
            label: "image".to_string(),
            count: image_count as i64,
        },
        LabelCountRow {
            label: "video".to_string(),
            count: video_count as i64,
        },
        LabelCountRow {
            label: "audio".to_string(),
            count: audio_count as i64,
        },
        LabelCountRow {
            label: "text".to_string(),
            count: text_count as i64,
        },
        LabelCountRow {
            label: "other".to_string(),
            count: other_count as i64,
        },
    ];

    let data = AnalyticsFileOverview {
        total_storage_bytes,
        total_files,
        avg_file_size,
        type_distribution: to_distribution(distribution_rows),
    };
    HttpResponse::Ok().json(AnalyticsResponse::ok(data))
}

#[get("/api/v1/admin/analytics/files/storage-trend")]
pub async fn get_admin_analytics_files_storage_trend(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    query: web::Query<AnalyticsQueryParams>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };
    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&query)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let (start, end) = normalize_range(&query);
    let app_id = resolve_app_id(&query);
    let tenant_id = if is_system_admin(&user) {
        None
    } else {
        Some(user.tenant_id)
    };

    let mut cursor = start;
    let mut items = Vec::new();
    while cursor <= end {
        let next = cursor + chrono::Duration::days(1);
        let value = sum_files(
            &pool,
            app_id,
            tenant_id,
            Some(start_of_day(cursor)),
            Some(start_of_day(next)),
        )
        .unwrap_or(0);
        items.push(AnalyticsTrendPoint {
            date: cursor.to_string(),
            value,
        });
        cursor = next;
    }

    HttpResponse::Ok().json(AnalyticsResponse::ok(json!({
        "start_date": start,
        "end_date": end,
        "granularity": query.granularity.clone().unwrap_or_else(|| "day".to_string()),
        "items": items
    })))
}

#[post("/api/v1/admin/analytics/export")]
// Established signature; bundling these parameters into a struct would change its API.
#[allow(clippy::too_many_arguments)]
pub async fn export_admin_analytics_csv(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    user: AuthenticatedUser,
    _permission: Permission,
    pool: Option<web::Data<DbPool>>,
    analytics: Option<web::Data<Arc<AnalyticsQueryService>>>,
    audit_manager: Option<web::Data<Arc<AuditLogManager>>>,
    body: web::Json<AnalyticsExportRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);
    let export_type = body.export_type.trim().to_lowercase();
    if export_type.is_empty() {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, "invalid_params"),
        )
        .with_details(json!({ "detail": "export_type is required" }))
        .to_response(StatusCode::BAD_REQUEST);
    }

    if !check_and_record_export_rate_limit(user.user_id) {
        return ErrorResponse::new(
            ErrorCode::InvalidParams,
            i18n.error(&locale, "invalid_params"),
        )
        .with_details(json!({ "detail": "export rate limited: max 3 times per 5 minutes" }))
        .to_response(StatusCode::TOO_MANY_REQUESTS);
    }

    let pool = match pool {
        Some(data) => data,
        None => {
            return analytics_query_error_response(
                &i18n,
                &locale,
                "database pool is not configured",
            );
        }
    };

    let params = AnalyticsQueryParams {
        app_id: body.app_id,
        start_date: body.start_date.clone(),
        end_date: body.end_date.clone(),
        granularity: body.granularity.clone(),
        platform_id: body.platform_id.clone(),
        mode: body.mode.clone(),
    };

    if let Err(err) = ensure_app_id_scope(&pool, &user, resolve_app_id(&params)) {
        return permission_denied_response(&i18n, &locale, &err);
    }

    let (start, end) = normalize_range(&params);

    let (filename, content) = match export_type.as_str() {
        "messages" => {
            let app_id = resolve_app_id(&params);
            let tenant_id = if is_system_admin(&user) {
                None
            } else {
                Some(user.tenant_id)
            };
            let total = count_messages(
                &pool,
                app_id,
                tenant_id,
                start_of_day(start),
                next_day_start(end),
                None,
            )
            .unwrap_or(0);
            let text_count = count_messages(
                &pool,
                app_id,
                tenant_id,
                start_of_day(start),
                next_day_start(end),
                Some(MessageTypeFilter::Text),
            )
            .unwrap_or(0);
            let image_count = count_messages(
                &pool,
                app_id,
                tenant_id,
                start_of_day(start),
                next_day_start(end),
                Some(MessageTypeFilter::Image),
            )
            .unwrap_or(0);
            let video_count = count_messages(
                &pool,
                app_id,
                tenant_id,
                start_of_day(start),
                next_day_start(end),
                Some(MessageTypeFilter::Video),
            )
            .unwrap_or(0);
            let known = text_count
                .saturating_add(image_count)
                .saturating_add(video_count);
            let file_count = total.saturating_sub(known);

            let rows = ["metric,value".to_string(),
                format!("total,{}", total),
                format!("text_count,{}", text_count),
                format!("image_count,{}", image_count),
                format!("video_count,{}", video_count),
                format!("file_count,{}", file_count)];
            (
                format!(
                    "analytics_messages_{}.csv",
                    Utc::now().format("%Y%m%d_%H%M%S")
                ),
                rows.join("\n"),
            )
        }
        "files" => {
            let app_id = resolve_app_id(&params);
            let tenant_id = if is_system_admin(&user) {
                None
            } else {
                Some(user.tenant_id)
            };
            let total_files = count_files(&pool, app_id, tenant_id, None).unwrap_or(0);
            let total_storage = sum_files(&pool, app_id, tenant_id, None, None).unwrap_or(0);
            let avg = total_storage.checked_div(total_files).unwrap_or(0);
            let rows = ["metric,value".to_string(),
                format!("total_files,{}", total_files),
                format!("total_storage_bytes,{}", total_storage),
                format!("avg_file_size,{}", avg)];
            (
                format!("analytics_files_{}.csv", Utc::now().format("%Y%m%d_%H%M%S")),
                rows.join("\n"),
            )
        }
        "platform" => {
            if !is_system_admin(&user) {
                return system_admin_only_response(&i18n, &locale);
            }
            let total_tenants = count_tenants(&pool).unwrap_or(0);
            let active_tenants = count_active_tenants(&pool).unwrap_or(0);
            let mut conn = match pool.get() {
                Ok(conn) => conn,
                Err(err) => {
                    return analytics_query_error_response(&i18n, &locale, &err.to_string())
                }
            };
            let total_users: i64 = users::table
                .filter(users::is_active.eq(true))
                .select(count_star())
                .first(&mut conn)
                .map_err(|err| err.to_string())
                .unwrap_or(0);
            let total_users = total_users.max(0) as u64;
            let total_messages_today = count_messages(
                &pool,
                resolve_app_id(&params),
                None,
                start_of_day(Utc::now().date_naive()),
                next_day_start(Utc::now().date_naive()),
                None,
            )
            .unwrap_or(0);
            let rows = ["metric,value".to_string(),
                format!("total_tenants,{}", total_tenants),
                format!("active_tenants,{}", active_tenants),
                format!("total_users,{}", total_users),
                format!("total_messages_today,{}", total_messages_today)];
            (
                format!(
                    "analytics_platform_{}.csv",
                    Utc::now().format("%Y%m%d_%H%M%S")
                ),
                rows.join("\n"),
            )
        }
        "users" => {
            let analytics = match analytics {
                Some(service) => service,
                None => {
                    return analytics_configuration_error_response(
                        &i18n,
                        &locale,
                        "analytics query service is not configured",
                    );
                }
            };
            let today = Utc::now().date_naive();
            let platform_id = normalize_platform_id(&params);
            let dau = analytics
                .get_dau(user.tenant_id, platform_id.as_deref(), today)
                .await
                .unwrap_or(0);
            let mau = analytics
                .get_mau(
                    user.tenant_id,
                    platform_id.as_deref(),
                    today.year(),
                    today.month(),
                )
                .await
                .unwrap_or(0);
            let rows = ["metric,value".to_string(),
                format!("dau,{}", dau),
                format!("mau,{}", mau)];
            (
                format!("analytics_users_{}.csv", Utc::now().format("%Y%m%d_%H%M%S")),
                rows.join("\n"),
            )
        }
        _ => {
            return ErrorResponse::new(ErrorCode::InvalidParams, i18n.error(&locale, "invalid_params"))
                .with_details(json!({ "detail": "unsupported export_type, allowed: users/messages/files/platform" }))
                .to_response(StatusCode::BAD_REQUEST);
        }
    };

    if let Some(audit) = audit_manager {
        audit
            .log_create(
                user.tenant_id,
                user.user_id,
                "analytics_export",
                &export_type,
                json!({
                    "path": req.path(),
                    "export_type": export_type,
                    "filename": filename,
                    "start_date": params.start_date,
                    "end_date": params.end_date,
                    "app_id": params.app_id,
                }),
            )
            .await;
    }

    let escaped = content
        .lines()
        .map(|line| {
            line.split(',')
                .map(analytics_csv_escape)
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect::<Vec<_>>()
        .join("\n");

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        json!({
            "filename": filename,
            "content": escaped,
            "export_type": export_type,
        }),
    ))
}
