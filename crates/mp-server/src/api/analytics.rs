//! 分析数据 API 端点
//!
//! 提供 DAU/MAU 及注册统计查询接口

use actix_web::{get, web, HttpResponse};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::analytics::{AnalyticsQueryService, DailyActiveStats, RegistrationStats};
use crate::middleware::auth::AuthenticatedUser;

/// DAU 查询参数
#[derive(Debug, Deserialize)]
pub struct DauQuery {
    /// 日期 (YYYY-MM-DD)
    pub date: String,
    /// 平台号 (可选)
    pub platform_id: Option<String>,
}

/// MAU 查询参数
#[derive(Debug, Deserialize)]
pub struct MauQuery {
    /// 年份
    pub year: i32,
    /// 月份 (1-12)
    pub month: u32,
    /// 平台号 (可选)
    pub platform_id: Option<String>,
}

/// 趋势查询参数
#[derive(Debug, Deserialize)]
pub struct TrendQuery {
    /// 开始日期 (YYYY-MM-DD)
    pub start_date: String,
    /// 结束日期 (YYYY-MM-DD)
    pub end_date: String,
    /// 平台号 (可选)
    pub platform_id: Option<String>,
}

/// 错误响应
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub code: i32,
    pub message: String,
}

/// 单值统计响应
#[derive(Debug, Serialize)]
pub struct CountResponse {
    pub code: i32,
    pub message: String,
    pub data: CountData,
}

#[derive(Debug, Serialize)]
pub struct CountData {
    pub count: u64,
}

/// 趋势统计响应
#[derive(Debug, Serialize)]
pub struct TrendResponse {
    pub code: i32,
    pub message: String,
    pub data: Vec<DailyActiveStats>,
}

/// 注册统计响应
#[derive(Debug, Serialize)]
pub struct RegistrationResponse {
    pub code: i32,
    pub message: String,
    pub data: Vec<RegistrationStats>,
}

/// 获取日活跃用户数
#[get("/api/v1/analytics/dau")]
pub async fn get_dau(
    query: web::Query<DauQuery>,
    analytics: web::Data<Arc<AnalyticsQueryService>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let date = match NaiveDate::parse_from_str(&query.date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => {
            return HttpResponse::BadRequest().json(ErrorResponse {
                code: 400,
                message: "Invalid date format. Use YYYY-MM-DD".to_string(),
            });
        }
    };

    let tenant_id = user.tenant_id;

    match analytics
        .get_dau(tenant_id, query.platform_id.as_deref(), date)
        .await
    {
        Ok(count) => HttpResponse::Ok().json(CountResponse {
            code: 0,
            message: "success".to_string(),
            data: CountData { count },
        }),
        Err(e) => {
            log::error!("Failed to query DAU: {}", e);
            HttpResponse::InternalServerError().json(ErrorResponse {
                code: 500,
                message: "Failed to query DAU".to_string(),
            })
        }
    }
}

/// 获取月活跃用户数
#[get("/api/v1/analytics/mau")]
pub async fn get_mau(
    query: web::Query<MauQuery>,
    analytics: web::Data<Arc<AnalyticsQueryService>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    if query.month < 1 || query.month > 12 {
        return HttpResponse::BadRequest().json(ErrorResponse {
            code: 400,
            message: "Month must be between 1 and 12".to_string(),
        });
    }

    let tenant_id = user.tenant_id;

    match analytics
        .get_mau(
            tenant_id,
            query.platform_id.as_deref(),
            query.year,
            query.month,
        )
        .await
    {
        Ok(count) => HttpResponse::Ok().json(CountResponse {
            code: 0,
            message: "success".to_string(),
            data: CountData { count },
        }),
        Err(e) => {
            log::error!("Failed to query MAU: {}", e);
            HttpResponse::InternalServerError().json(ErrorResponse {
                code: 500,
                message: "Failed to query MAU".to_string(),
            })
        }
    }
}

/// 获取日活趋势
#[get("/api/v1/analytics/dau/trend")]
pub async fn get_dau_trend(
    query: web::Query<TrendQuery>,
    analytics: web::Data<Arc<AnalyticsQueryService>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let start_date = match NaiveDate::parse_from_str(&query.start_date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => {
            return HttpResponse::BadRequest().json(ErrorResponse {
                code: 400,
                message: "Invalid start_date format. Use YYYY-MM-DD".to_string(),
            });
        }
    };

    let end_date = match NaiveDate::parse_from_str(&query.end_date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => {
            return HttpResponse::BadRequest().json(ErrorResponse {
                code: 400,
                message: "Invalid end_date format. Use YYYY-MM-DD".to_string(),
            });
        }
    };

    if end_date < start_date {
        return HttpResponse::BadRequest().json(ErrorResponse {
            code: 400,
            message: "end_date must be >= start_date".to_string(),
        });
    }

    let tenant_id = user.tenant_id;

    match analytics
        .get_dau_trend(
            tenant_id,
            query.platform_id.as_deref(),
            start_date,
            end_date,
        )
        .await
    {
        Ok(data) => HttpResponse::Ok().json(TrendResponse {
            code: 0,
            message: "success".to_string(),
            data,
        }),
        Err(e) => {
            log::error!("Failed to query DAU trend: {}", e);
            HttpResponse::InternalServerError().json(ErrorResponse {
                code: 500,
                message: "Failed to query DAU trend".to_string(),
            })
        }
    }
}

/// 获取注册统计
#[get("/api/v1/analytics/registrations")]
pub async fn get_registration_stats(
    query: web::Query<TrendQuery>,
    analytics: web::Data<Arc<AnalyticsQueryService>>,
    user: AuthenticatedUser,
) -> HttpResponse {
    let start_date = match NaiveDate::parse_from_str(&query.start_date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => {
            return HttpResponse::BadRequest().json(ErrorResponse {
                code: 400,
                message: "Invalid start_date format. Use YYYY-MM-DD".to_string(),
            });
        }
    };

    let end_date = match NaiveDate::parse_from_str(&query.end_date, "%Y-%m-%d") {
        Ok(d) => d,
        Err(_) => {
            return HttpResponse::BadRequest().json(ErrorResponse {
                code: 400,
                message: "Invalid end_date format. Use YYYY-MM-DD".to_string(),
            });
        }
    };

    if end_date < start_date {
        return HttpResponse::BadRequest().json(ErrorResponse {
            code: 400,
            message: "end_date must be >= start_date".to_string(),
        });
    }

    let tenant_id = user.tenant_id;

    match analytics
        .get_registration_stats(
            tenant_id,
            query.platform_id.as_deref(),
            start_date,
            end_date,
        )
        .await
    {
        Ok(data) => HttpResponse::Ok().json(RegistrationResponse {
            code: 0,
            message: "success".to_string(),
            data,
        }),
        Err(e) => {
            log::error!("Failed to query registration stats: {}", e);
            HttpResponse::InternalServerError().json(ErrorResponse {
                code: 500,
                message: "Failed to query registration stats".to_string(),
            })
        }
    }
}

/// 配置分析 API 路由
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(get_dau)
        .service(get_mau)
        .service(get_dau_trend)
        .service(get_registration_stats);
}
