//! Billing / Quota 管理 API

use std::collections::HashSet;

use actix_web::{get, post, put, web, HttpRequest, HttpResponse};
use serde::{Deserialize, Serialize};

use crate::errors::{ErrorCode, ErrorResponse, SuccessResponse};
use crate::i18n::I18n;
use crate::middleware::i18n::get_locale;
use crate::middleware::TenantContext;
use crate::services::{global_billing_service, BillingQuotaConfig, BillingService, BillingTier};

fn require_system_admin(tenant_ctx: &TenantContext) -> Result<(), ErrorCode> {
    if tenant_ctx.is_system_admin {
        Ok(())
    } else {
        Err(ErrorCode::PermissionDenied)
    }
}

fn validate_app_id(app_id: i64) -> Result<i64, ErrorCode> {
    if app_id > 0 {
        Ok(app_id)
    } else {
        Err(ErrorCode::InvalidParams)
    }
}

#[derive(Debug, Clone, Serialize)]
struct BillingQuotaView {
    app_id: i64,
    message_per_minute: u64,
    upload_bytes_per_day: u64,
    supergroup_total: u64,
    disabled_features: Vec<String>,
}

impl BillingQuotaView {
    fn from_quota(app_id: i64, quota: BillingQuotaConfig) -> Self {
        let mut disabled_features = quota.disabled_features.into_iter().collect::<Vec<_>>();
        disabled_features.sort();
        Self {
            app_id,
            message_per_minute: quota.message_per_minute,
            upload_bytes_per_day: quota.upload_bytes_per_day,
            supergroup_total: quota.supergroup_total,
            disabled_features,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateBillingQuotaRequest {
    pub message_per_minute: Option<u64>,
    pub upload_bytes_per_day: Option<u64>,
    pub supergroup_total: Option<u64>,
    pub disabled_features: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
struct BillingUsageView {
    app_id: i64,
    message_window_start: i64,
    message_count: u64,
    upload_day_key: i32,
    upload_bytes: u64,
    supergroup_count: u64,
}

#[derive(Debug, Clone, Serialize)]
struct BillingAlertView {
    level: String,
    code: String,
    message: String,
}

#[get("/api/v1/admin/billing/quotas")]
pub async fn list_billing_quotas(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let service = global_billing_service();
    let mut rows = service
        .list_quota_entries()
        .into_iter()
        .map(|(app_id, quota)| BillingQuotaView::from_quota(app_id, quota))
        .collect::<Vec<_>>();
    rows.sort_by_key(|row| row.app_id);
    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), rows))
}

#[get("/api/v1/admin/billing/quotas/{app_id}")]
pub async fn get_billing_quota(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let service = global_billing_service();
    let quota = service.quota_of(app_id);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        BillingQuotaView::from_quota(app_id, quota),
    ))
}

#[put("/api/v1/admin/billing/quotas/{app_id}")]
pub async fn update_billing_quota(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
    body: web::Json<UpdateBillingQuotaRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let service = global_billing_service();
    let mut quota = service.quota_of(app_id);
    if let Some(v) = body.message_per_minute {
        quota.message_per_minute = v;
    }
    if let Some(v) = body.upload_bytes_per_day {
        quota.upload_bytes_per_day = v;
    }
    if let Some(v) = body.supergroup_total {
        quota.supergroup_total = v;
    }
    if let Some(features) = &body.disabled_features {
        quota.disabled_features = features
            .iter()
            .map(|feature| feature.trim().to_string())
            .filter(|feature| !feature.is_empty())
            .collect::<HashSet<_>>();
    }
    service.set_quota(app_id, quota.clone());

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        BillingQuotaView::from_quota(app_id, quota),
    ))
}

#[get("/api/v1/admin/billing/usage/{app_id}")]
pub async fn get_billing_usage(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let usage = global_billing_service().usage_of(app_id);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        BillingUsageView {
            app_id,
            message_window_start: usage.message_window_start,
            message_count: usage.message_count,
            upload_day_key: usage.upload_day_key,
            upload_bytes: usage.upload_bytes,
            supergroup_count: usage.supergroup_count,
        },
    ))
}

#[get("/api/v1/admin/billing/alerts/{app_id}")]
pub async fn get_billing_alerts(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let service = global_billing_service();
    let quota = service.quota_of(app_id);
    let usage = service.usage_of(app_id);
    let mut alerts = Vec::new();

    if quota.message_per_minute > 0 {
        let ratio = usage.message_count.saturating_mul(100) / quota.message_per_minute.max(1);
        if ratio >= 80 {
            alerts.push(BillingAlertView {
                level: if ratio >= 100 { "critical" } else { "warning" }.to_string(),
                code: "message_quota_high".to_string(),
                message: format!(
                    "message quota usage high: {}/{} per minute",
                    usage.message_count, quota.message_per_minute
                ),
            });
        }
    }

    if quota.upload_bytes_per_day > 0 {
        let ratio = usage.upload_bytes.saturating_mul(100) / quota.upload_bytes_per_day.max(1);
        if ratio >= 80 {
            alerts.push(BillingAlertView {
                level: if ratio >= 100 { "critical" } else { "warning" }.to_string(),
                code: "upload_quota_high".to_string(),
                message: format!(
                    "upload quota usage high: {}/{} bytes per day",
                    usage.upload_bytes, quota.upload_bytes_per_day
                ),
            });
        }
    }

    if quota.supergroup_total > 0 {
        let ratio = usage.supergroup_count.saturating_mul(100) / quota.supergroup_total.max(1);
        if ratio >= 80 {
            alerts.push(BillingAlertView {
                level: if ratio >= 100 { "critical" } else { "warning" }.to_string(),
                code: "supergroup_quota_high".to_string(),
                message: format!(
                    "supergroup quota usage high: {}/{}",
                    usage.supergroup_count, quota.supergroup_total
                ),
            });
        }
    }

    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), alerts))
}

// ──────── 用量历史 API ────────

/// 获取指定 app 的消息用量历史记录
#[get("/api/v1/admin/billing/usage/{app_id}/history")]
pub async fn get_billing_usage_history(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
    query: web::Query<UsageHistoryQuery>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let limit = query.limit.unwrap_or(100).min(1000) as usize;
    let service = global_billing_service();
    let history = service.get_usage_history(app_id, limit);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        serde_json::json!({
            "app_id": app_id,
            "entries": history,
            "count": history.len(),
        }),
    ))
}

#[derive(Debug, Clone, Deserialize)]
struct UsageHistoryQuery {
    pub limit: Option<u32>,
}

// ──────── 订阅层级管理 ────────

#[derive(Debug, Clone, Serialize)]
struct BillingTierView {
    app_id: i64,
    tier: String,
    quota: BillingQuotaView,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SetBillingTierRequest {
    pub tier: String,
}

/// 获取可用的订阅层级列表及其预设配额
#[get("/api/v1/admin/billing/tiers")]
pub async fn list_billing_tiers(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let tiers = [BillingTier::Free, BillingTier::Pro, BillingTier::Enterprise];
    let views: Vec<serde_json::Value> = tiers
        .iter()
        .map(|t| {
            let quota = t.default_quota();
            serde_json::json!({
                "tier": t.as_str(),
                "quota": {
                    "message_per_minute": quota.message_per_minute,
                    "upload_bytes_per_day": quota.upload_bytes_per_day,
                    "supergroup_total": quota.supergroup_total,
                    "disabled_features": quota.disabled_features.into_iter().collect::<Vec<_>>(),
                }
            })
        })
        .collect();

    HttpResponse::Ok().json(SuccessResponse::with_data("success".to_string(), views))
}

/// 获取指定 app 的当前订阅层级
#[get("/api/v1/admin/billing/tiers/{app_id}")]
pub async fn get_billing_tier(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let service = global_billing_service();
    let tier = service.tier_of(app_id);
    let quota = service.quota_of(app_id);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        BillingTierView {
            app_id,
            tier: tier.as_str().to_string(),
            quota: BillingQuotaView::from_quota(app_id, quota),
        },
    ))
}

/// 设置指定 app 的订阅层级
#[put("/api/v1/admin/billing/tiers/{app_id}")]
pub async fn set_billing_tier(
    req: HttpRequest,
    i18n: web::Data<I18n>,
    tenant_ctx: TenantContext,
    path: web::Path<i64>,
    body: web::Json<SetBillingTierRequest>,
) -> HttpResponse {
    let locale = get_locale(&req);
    if let Err(code) = require_system_admin(&tenant_ctx) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    let app_id = match validate_app_id(path.into_inner()) {
        Ok(v) => v,
        Err(code) => {
            let msg = i18n.error(&locale, code.i18n_key());
            return ErrorResponse::new(code, msg).to_response(code.http_status());
        }
    };

    let tier = match BillingTier::from_str_name(&body.tier) {
        Some(t) => t,
        None => {
            let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
            return ErrorResponse::new(ErrorCode::InvalidParams, msg)
                .to_response(ErrorCode::InvalidParams.http_status());
        }
    };

    let service = global_billing_service();
    service.set_tier(app_id, tier);
    let quota = service.quota_of(app_id);
    HttpResponse::Ok().json(SuccessResponse::with_data(
        "success".to_string(),
        BillingTierView {
            app_id,
            tier: tier.as_str().to_string(),
            quota: BillingQuotaView::from_quota(app_id, quota),
        },
    ))
}

// ---------------------------------------------------------------------------
// Billing Webhook (Stripe / 支付回调)
// ---------------------------------------------------------------------------

/// 支付提供商 Webhook 事件类型
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebhookEventType {
    /// 订阅成功变更（升级/降级）
    SubscriptionUpdated,
    /// 支付成功
    PaymentSucceeded,
    /// 支付失败
    PaymentFailed,
    /// 订阅取消
    SubscriptionCanceled,
}

/// Webhook 请求体
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BillingWebhookPayload {
    /// 事件唯一标识（幂等键）
    pub event_id: String,
    /// 事件类型
    pub event_type: WebhookEventType,
    /// 关联应用 ID
    pub app_id: i64,
    /// 目标计费层级（subscription_updated / payment_succeeded 时提供）
    pub tier: Option<String>,
    /// UNIX 时间戳
    pub timestamp: i64,
}

/// Webhook 处理结果
#[derive(Debug, Clone, Serialize)]
struct WebhookResultView {
    event_id: String,
    status: String,
    app_id: i64,
    tier: Option<String>,
}

/// Webhook Secret 配置包装
#[derive(Debug, Clone)]
pub struct WebhookSecretConfig {
    pub secret: String,
}

impl WebhookSecretConfig {
    /// 从环境变量 `BILLING_WEBHOOK_SECRET` 加载
    pub fn from_env() -> Self {
        Self {
            secret: std::env::var("BILLING_WEBHOOK_SECRET").unwrap_or_default(),
        }
    }
}

/// 验证 Webhook 签名 (HMAC-SHA256)
///
/// 签名通过 `X-Webhook-Signature` 请求头传递，格式为 hex 编码。
fn verify_webhook_signature(req: &HttpRequest, body: &[u8], secret: &str) -> Result<(), ErrorCode> {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    if secret.is_empty() {
        tracing::warn!("BILLING_WEBHOOK_SECRET not configured, rejecting webhook");
        return Err(ErrorCode::PermissionDenied);
    }

    let signature = req
        .headers()
        .get("X-Webhook-Signature")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();

    if signature.is_empty() {
        return Err(ErrorCode::PermissionDenied);
    }

    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|_| ErrorCode::General)?;
    mac.update(body);

    let expected = hex::encode(mac.finalize().into_bytes());
    if !constant_time_eq(expected.as_bytes(), signature.as_bytes()) {
        tracing::warn!("webhook signature mismatch");
        return Err(ErrorCode::PermissionDenied);
    }

    Ok(())
}

/// 常数时间比较，防止 timing side-channel
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

/// POST /api/v1/billing/webhook
///
/// 接收支付提供商 (Stripe 等) 的回调事件。
/// 根据事件类型自动调整应用的计费层级和配额。
///
/// 安全: 通过 HMAC-SHA256 签名验证请求来源。
#[post("/api/v1/billing/webhook")]
pub async fn billing_webhook(
    req: HttpRequest,
    body: web::Bytes,
    i18n: web::Data<I18n>,
    webhook_cfg: web::Data<WebhookSecretConfig>,
) -> HttpResponse {
    let locale = get_locale(&req);

    // 1. 验证签名
    if let Err(code) = verify_webhook_signature(&req, &body, &webhook_cfg.secret) {
        let msg = i18n.error(&locale, code.i18n_key());
        return ErrorResponse::new(code, msg).to_response(code.http_status());
    }

    // 2. 解析负载
    let payload: BillingWebhookPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("webhook payload parse error: {}", e);
            let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
            return ErrorResponse::new(ErrorCode::InvalidParams, msg)
                .to_response(ErrorCode::InvalidParams.http_status());
        }
    };

    // 3. 校验 app_id
    if payload.app_id <= 0 {
        let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
        return ErrorResponse::new(ErrorCode::InvalidParams, msg)
            .to_response(ErrorCode::InvalidParams.http_status());
    }

    // 3a. 时间戳新鲜度校验（±5 分钟窗口，防重放）
    if !BillingService::is_timestamp_valid(payload.timestamp) {
        tracing::warn!(
            "webhook rejected: timestamp {} outside tolerance window, event_id={}",
            payload.timestamp,
            payload.event_id
        );
        let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
        return ErrorResponse::new(ErrorCode::InvalidParams, msg)
            .to_response(ErrorCode::InvalidParams.http_status());
    }

    // 3b. 事件幂等去重
    if payload.event_id.is_empty() {
        tracing::warn!("webhook rejected: empty event_id");
        let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
        return ErrorResponse::new(ErrorCode::InvalidParams, msg)
            .to_response(ErrorCode::InvalidParams.http_status());
    }

    let service = global_billing_service();

    if service.is_duplicate_event(&payload.event_id) {
        tracing::info!(
            "webhook duplicate skipped: event_id={}, app_id={}",
            payload.event_id,
            payload.app_id
        );
        return HttpResponse::Ok().json(SuccessResponse::with_data(
            "webhook_duplicate".to_string(),
            WebhookResultView {
                event_id: payload.event_id,
                status: "duplicate".to_string(),
                app_id: payload.app_id,
                tier: None,
            },
        ));
    }

    tracing::info!(
        "billing webhook received: event_id={}, type={:?}, app_id={}",
        payload.event_id,
        payload.event_type,
        payload.app_id
    );

    // 4. 按事件类型处理
    let result_tier = match payload.event_type {
        WebhookEventType::SubscriptionUpdated | WebhookEventType::PaymentSucceeded => {
            let tier_str = payload.tier.as_deref().unwrap_or("free");
            match BillingTier::from_str_name(tier_str) {
                Some(tier) => {
                    service.set_tier(payload.app_id, tier);
                    tracing::info!(
                        "billing tier updated via webhook: app_id={}, tier={}",
                        payload.app_id,
                        tier.as_str()
                    );
                    Some(tier.as_str().to_string())
                }
                None => {
                    tracing::warn!(
                        "webhook unknown tier '{}' for app_id={}",
                        tier_str,
                        payload.app_id
                    );
                    let msg = i18n.error(&locale, ErrorCode::InvalidParams.i18n_key());
                    return ErrorResponse::new(ErrorCode::InvalidParams, msg)
                        .to_response(ErrorCode::InvalidParams.http_status());
                }
            }
        }
        WebhookEventType::PaymentFailed => {
            // 支付失败：降级至 Free
            service.set_tier(payload.app_id, BillingTier::Free);
            tracing::warn!(
                "billing downgraded to free due to payment failure: app_id={}",
                payload.app_id
            );
            Some("free".to_string())
        }
        WebhookEventType::SubscriptionCanceled => {
            // 订阅取消：设置 7 天宽限期，期间保留原有配额
            let grace_days: i64 = 7;
            let grace_until = chrono::Utc::now().timestamp() + grace_days * 86400;
            service.set_grace_period(payload.app_id, grace_until);
            tracing::info!(
                "billing subscription canceled with grace period: app_id={}, grace_until={}",
                payload.app_id,
                grace_until,
            );
            let current_tier = service.tier_of(payload.app_id);
            Some(current_tier.as_str().to_string())
        }
    };

    // 5. 记录已处理事件（幂等防线）并定期清理
    service.record_event(payload.event_id.clone());
    service.purge_stale_events();

    HttpResponse::Ok().json(SuccessResponse::with_data(
        "webhook_processed".to_string(),
        WebhookResultView {
            event_id: payload.event_id,
            status: "processed".to_string(),
            app_id: payload.app_id,
            tier: result_tier,
        },
    ))
}

pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(list_billing_quotas)
        .service(get_billing_quota)
        .service(update_billing_quota)
        .service(get_billing_usage)
        .service(get_billing_usage_history)
        .service(get_billing_alerts)
        .service(list_billing_tiers)
        .service(get_billing_tier)
        .service(set_billing_tier)
        .service(billing_webhook);
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use actix_web::{
        dev::Service,
        http::StatusCode,
        test::{self, TestRequest},
        web, App, HttpMessage,
    };
    use serde_json::Value;
    use uuid::Uuid;

    use super::{configure, UpdateBillingQuotaRequest};
    use crate::errors::ErrorCode;
    use crate::i18n::I18n;
    use crate::middleware::{tenant_status, TenantContext, SYSTEM_ADMIN_TENANT_ID};
    use crate::services::billing_checker::BillingChecker;
    use crate::services::{global_billing_service, BillingTier, InMemoryBillingChecker};

    fn i18n_data() -> web::Data<I18n> {
        let locales_dir = format!("{}/locales", env!("CARGO_MANIFEST_DIR"));
        let i18n = I18n::new(&locales_dir).expect("i18n should load locale files");
        web::Data::new(i18n)
    }

    fn system_admin_ctx() -> TenantContext {
        TenantContext {
            tenant_id: Uuid::parse_str(SYSTEM_ADMIN_TENANT_ID).expect("valid admin tenant id"),
            tenant_domain: "system".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: true,
        }
    }

    fn normal_tenant_ctx() -> TenantContext {
        TenantContext {
            tenant_id: Uuid::new_v4(),
            tenant_domain: "tenant-a.example.com".to_string(),
            tenant_status: tenant_status::ACTIVE.to_string(),
            is_system_admin: false,
        }
    }

    fn unique_app_id() -> i64 {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time should be after epoch");
        9_000_000_000_i64 + (now.as_nanos() % 1_000_000) as i64
    }

    async fn call_json(
        tenant_ctx: TenantContext,
        req: actix_web::test::TestRequest,
    ) -> (StatusCode, Value) {
        let app = test::init_service(
            App::new()
                .app_data(i18n_data())
                .wrap_fn(move |req, srv| {
                    req.extensions_mut().insert(tenant_ctx.clone());
                    srv.call(req)
                })
                .configure(configure),
        )
        .await;
        let resp = test::call_service(&app, req.to_request()).await;
        let status = resp.status();
        let body: Value = test::read_body_json(resp).await;
        (status, body)
    }

    #[actix_web::test]
    async fn list_billing_quotas_requires_system_admin() {
        let (status, body) = call_json(
            normal_tenant_ctx(),
            TestRequest::get().uri("/api/v1/admin/billing/quotas"),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            body["code"].as_i64(),
            Some(ErrorCode::PermissionDenied as i64)
        );
    }

    #[actix_web::test]
    async fn get_billing_quota_rejects_invalid_app_id() {
        let (status, body) = call_json(
            system_admin_ctx(),
            TestRequest::get().uri("/api/v1/admin/billing/quotas/0"),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["code"].as_i64(), Some(ErrorCode::InvalidParams as i64));
    }

    #[actix_web::test]
    async fn update_quota_then_usage_and_alerts_follow_state() {
        let app_id = unique_app_id();
        let service = global_billing_service();

        let (update_status, update_body) = call_json(
            system_admin_ctx(),
            TestRequest::put()
                .uri(&format!("/api/v1/admin/billing/quotas/{app_id}"))
                .set_json(UpdateBillingQuotaRequest {
                    message_per_minute: Some(10),
                    upload_bytes_per_day: Some(100),
                    supergroup_total: Some(5),
                    disabled_features: Some(vec![
                        "messages.edit".to_string(),
                        " channels.create ".to_string(),
                        "".to_string(),
                    ]),
                }),
        )
        .await;
        assert_eq!(update_status, StatusCode::OK);
        assert_eq!(update_body["code"].as_i64(), Some(0));
        assert_eq!(update_body["data"]["app_id"].as_i64(), Some(app_id));
        assert_eq!(update_body["data"]["message_per_minute"].as_u64(), Some(10));
        assert_eq!(
            update_body["data"]["disabled_features"]
                .as_array()
                .expect("disabled features should be array")
                .len(),
            2
        );

        let checker = InMemoryBillingChecker::new(service.clone());
        for _ in 0..8 {
            checker
                .check_message_quota(app_id)
                .await
                .expect("message quota should allow until threshold");
        }
        checker
            .check_upload_quota(app_id, 80)
            .await
            .expect("upload quota should allow");
        for _ in 0..4 {
            checker
                .check_supergroup_quota(app_id)
                .await
                .expect("supergroup quota should allow until threshold");
        }

        let (usage_status, usage_body) = call_json(
            system_admin_ctx(),
            TestRequest::get().uri(&format!("/api/v1/admin/billing/usage/{app_id}")),
        )
        .await;
        assert_eq!(usage_status, StatusCode::OK);
        assert_eq!(usage_body["code"].as_i64(), Some(0));
        assert_eq!(usage_body["data"]["message_count"].as_u64(), Some(8));
        assert_eq!(usage_body["data"]["upload_bytes"].as_u64(), Some(80));
        assert_eq!(usage_body["data"]["supergroup_count"].as_u64(), Some(4));

        let (alerts_status, alerts_body) = call_json(
            system_admin_ctx(),
            TestRequest::get().uri(&format!("/api/v1/admin/billing/alerts/{app_id}")),
        )
        .await;
        assert_eq!(alerts_status, StatusCode::OK);
        assert_eq!(alerts_body["code"].as_i64(), Some(0));
        let alerts = alerts_body["data"]
            .as_array()
            .expect("alerts data should be array");
        assert_eq!(
            alerts.len(),
            3,
            "three quota domains should have warning alerts"
        );
        let mut alert_codes = alerts
            .iter()
            .filter_map(|item| item["code"].as_str())
            .collect::<Vec<_>>();
        alert_codes.sort_unstable();
        assert_eq!(
            alert_codes,
            vec![
                "message_quota_high",
                "supergroup_quota_high",
                "upload_quota_high"
            ]
        );

        for _ in 0..2 {
            checker
                .check_message_quota(app_id)
                .await
                .expect("message quota should still allow until hard limit");
        }
        let denied = checker
            .check_message_quota(app_id)
            .await
            .expect_err("message quota should deny after hitting limit");
        assert_eq!(
            denied.resource.as_deref(),
            Some("message"),
            "denied resource should mark message"
        );

        let (recover_status, recover_body) = call_json(
            system_admin_ctx(),
            TestRequest::put()
                .uri(&format!("/api/v1/admin/billing/quotas/{app_id}"))
                .set_json(UpdateBillingQuotaRequest {
                    message_per_minute: Some(20),
                    upload_bytes_per_day: None,
                    supergroup_total: None,
                    disabled_features: None,
                }),
        )
        .await;
        assert_eq!(recover_status, StatusCode::OK);
        assert_eq!(
            recover_body["data"]["message_per_minute"].as_u64(),
            Some(20),
            "quota update should take effect"
        );
        checker
            .check_message_quota(app_id)
            .await
            .expect("increasing quota should recover request allowance");
    }

    // -----------------------------------------------------------------------
    // Webhook tests
    // -----------------------------------------------------------------------

    fn make_webhook_signature(secret: &str, body: &[u8]) -> String {
        use hmac::{Hmac, Mac};
        use sha2::Sha256;
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        hex::encode(mac.finalize().into_bytes())
    }

    fn webhook_app(
        secret: &str,
    ) -> App<
        impl actix_web::dev::ServiceFactory<
            actix_web::dev::ServiceRequest,
            Config = (),
            Response = actix_web::dev::ServiceResponse,
            Error = actix_web::Error,
            InitError = (),
        >,
    > {
        App::new()
            .app_data(i18n_data())
            .app_data(web::Data::new(super::WebhookSecretConfig {
                secret: secret.to_string(),
            }))
            .configure(configure)
    }

    #[actix_web::test]
    async fn webhook_subscription_updated_sets_tier() {
        let secret = "test-webhook-secret-1234";
        let app = test::init_service(webhook_app(secret)).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_001",
            "event_type": "subscription_updated",
            "app_id": 999,
            "tier": "pro",
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["data"]["status"].as_str(), Some("processed"));
        assert_eq!(body["data"]["tier"].as_str(), Some("pro"));

        let service = global_billing_service();
        assert_eq!(service.tier_of(999), BillingTier::Pro);
    }

    #[actix_web::test]
    async fn webhook_payment_failed_downgrades_to_free() {
        let secret = "test-webhook-secret-5678";
        let service = global_billing_service();
        service.set_tier(998, BillingTier::Enterprise);

        let app = test::init_service(webhook_app(secret)).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_002",
            "event_type": "payment_failed",
            "app_id": 998,
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(service.tier_of(998), BillingTier::Free);
    }

    #[actix_web::test]
    async fn webhook_rejects_invalid_signature() {
        let app = test::init_service(webhook_app("correct-secret")).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_003",
            "event_type": "subscription_updated",
            "app_id": 997,
            "tier": "pro",
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let wrong_sig = make_webhook_signature("wrong-secret", &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", wrong_sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn webhook_rejects_missing_signature() {
        let app = test::init_service(webhook_app("some-secret")).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_004",
            "event_type": "subscription_updated",
            "app_id": 996,
            "tier": "pro",
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[actix_web::test]
    async fn webhook_subscription_canceled_downgrades() {
        let secret = "cancel-secret";
        let service = global_billing_service();
        service.set_tier(995, BillingTier::Pro);

        let app = test::init_service(webhook_app(secret)).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_005",
            "event_type": "subscription_canceled",
            "app_id": 995,
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        // 取消后进入宽限期，tier 保持 Pro 直到宽限期结束
        assert_eq!(service.tier_of(995), BillingTier::Pro);
        // 验证宽限期已设置（7 天后过期）
        let grace = service.grace_period_until(995);
        assert!(grace.is_some());
        let grace_until = grace.unwrap();
        assert!(grace_until > now_ts);
        assert!(grace_until <= now_ts + 7 * 86400 + 1);
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(super::constant_time_eq(b"hello", b"hello"));
        assert!(!super::constant_time_eq(b"hello", b"world"));
        assert!(!super::constant_time_eq(b"hello", b"hell"));
    }

    #[actix_web::test]
    async fn webhook_rejects_duplicate_event_id() {
        let secret = "dedup-secret";
        let app = test::init_service(webhook_app(secret)).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "evt_dedup_001",
            "event_type": "subscription_updated",
            "app_id": 990,
            "tier": "pro",
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        // 第一次请求：正常处理
        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes.clone())
            .to_request();
        let resp = app.call(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["data"]["status"].as_str(), Some("processed"));

        // 第二次请求（相同 event_id）：应返回 duplicate
        let req2 = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();
        let resp2 = app.call(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        let body2: Value = test::read_body_json(resp2).await;
        assert_eq!(body2["data"]["status"].as_str(), Some("duplicate"));
    }

    #[actix_web::test]
    async fn webhook_rejects_expired_timestamp() {
        let secret = "ts-secret";
        let app = test::init_service(webhook_app(secret)).await;

        // 使用 10 分钟前的时间戳（超出 5 分钟容忍窗口）
        let old_ts = chrono::Utc::now().timestamp() - 600;
        let payload = serde_json::json!({
            "event_id": "evt_expired_001",
            "event_type": "subscription_updated",
            "app_id": 989,
            "tier": "pro",
            "timestamp": old_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expired timestamp should be rejected"
        );
    }

    #[actix_web::test]
    async fn webhook_rejects_empty_event_id() {
        let secret = "empty-id-secret";
        let app = test::init_service(webhook_app(secret)).await;

        let now_ts = chrono::Utc::now().timestamp();
        let payload = serde_json::json!({
            "event_id": "",
            "event_type": "subscription_updated",
            "app_id": 988,
            "tier": "pro",
            "timestamp": now_ts
        });
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        let sig = make_webhook_signature(secret, &body_bytes);

        let req = TestRequest::post()
            .uri("/api/v1/billing/webhook")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("X-Webhook-Signature", sig.as_str()))
            .set_payload(body_bytes)
            .to_request();

        let resp = app.call(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "empty event_id should be rejected"
        );
    }
}
