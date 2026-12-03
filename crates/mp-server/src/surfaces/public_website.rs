//! Anonymous locale and announcement directory for the public website.

use std::collections::{BTreeMap, HashMap};

use actix_web::{web, HttpRequest};
use chrono::{DateTime, Utc};
use mp_contract::{
    server::{mount_scoped, Handle, RawJson},
    PublicAnnouncementsList, PublicAnnouncementsListRequest, PublicLocalesGet,
    PublicLocalesGetRequest, PublicLocalesGetResponse,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    db::DbPool,
    errors::{ErrorCode, JsonApiError, PagedResponse},
    i18n::SUPPORTED_LOCALES,
    pagination::{CreatedAtOnly, PageParams},
    repository::diesel_impl::public_website,
};

use super::{mount_method, success_message};

const DEFAULT_LOCALE: &str = "zh-CN";
const MAX_ANNOUNCEMENTS: usize = 50;
#[cfg(feature = "redis-cache")]
const ANNOUNCEMENT_CACHE_KEY: &str = "mp:public:website-announcements:v1";

/// Dependencies for the published site directory on PostgreSQL.
pub(crate) struct PublicWebsiteRuntime {
    pool: DbPool,
    #[cfg(feature = "redis-cache")]
    cache: Option<mp_infra::cache::CacheClient>,
}

impl PublicWebsiteRuntime {
    /// Creates the directory runtime with the API's restricted serving pool.
    #[allow(dead_code)] // The service binary assembles the runtime for its public surface.
    pub(crate) fn new(pool: DbPool) -> Self {
        Self {
            pool,
            #[cfg(feature = "redis-cache")]
            cache: None,
        }
    }

    /// Enables the optional cache for the announcement source records.
    #[cfg(feature = "redis-cache")]
    #[allow(dead_code)] // The service binary injects its environment-scoped cache.
    pub(crate) fn with_cache(mut self, cache: Option<mp_infra::cache::CacheClient>) -> Self {
        self.cache = cache;
        self
    }

    /// Reads the directory through the same restricted projection for both endpoints.
    async fn setting(&self, key: &'static str) -> Result<Option<Value>, JsonApiError> {
        public_website::setting(self.pool.clone(), key)
            .await
            .map_err(|error| {
                tracing::error!(%error, key, "public website setting unavailable");
                JsonApiError::new(ErrorCode::ServiceUnavailable)
            })
    }

    /// Caches the source list for 60 seconds so publication windows can be evaluated on every request.
    async fn announcements(&self) -> Result<Vec<Announcement>, JsonApiError> {
        #[cfg(feature = "redis-cache")]
        let mut connection = match &self.cache {
            Some(cache) => cache.connect().await.ok(),
            None => None,
        };
        #[cfg(feature = "redis-cache")]
        if let Some(connection) = connection.as_mut() {
            if let Ok(Some(payload)) = connection
                .get::<Option<Vec<u8>>>(ANNOUNCEMENT_CACHE_KEY)
                .await
            {
                if let Ok(list) = serde_json::from_slice(&payload) {
                    return Ok(list);
                }
            }
        }
        let data = self.setting("announcements").await?;
        let list = parse_announcements(data);
        #[cfg(feature = "redis-cache")]
        if let Some(mut connection) = connection {
            if let Ok(payload) = serde_json::to_vec(&list) {
                if let Err(error) = connection
                    .set(ANNOUNCEMENT_CACHE_KEY, &payload, Some(60))
                    .await
                {
                    tracing::debug!(%error, "public website cache write failed");
                }
            }
        }
        Ok(list)
    }
}

/// Registers the two generated public methods using their standard response envelopes.
pub(super) fn mount(cfg: &mut web::ServiceConfig, prefix: &str) {
    mount_method::<PublicLocalesGet, _>(cfg, prefix, Locales);
    mount_scoped::<PublicAnnouncementsList, _, _>(cfg, prefix, Announcements, RawJson);
}

/// Resolves the production directory dependencies installed on the public API role.
fn runtime(request: &HttpRequest) -> Result<&PublicWebsiteRuntime, JsonApiError> {
    request
        .app_data::<web::Data<PublicWebsiteRuntime>>()
        .map(web::Data::get_ref)
        .ok_or_else(|| JsonApiError::new(ErrorCode::ServiceUnavailable))
}

#[derive(Clone, Copy)]
struct Locales;

impl Handle<PublicLocalesGet> for Locales {
    type Error = JsonApiError;

    /// Returns platform-enabled languages with the platform default.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        _: PublicLocalesGetRequest,
    ) -> Result<PublicLocalesGetResponse, JsonApiError> {
        let configured = runtime(&request)?.setting("locales").await?;
        let mut supported = Vec::new();
        if let Some(Value::Array(values)) = configured {
            for value in values {
                if let Value::String(locale) = value {
                    if SUPPORTED_LOCALES.contains(&locale.as_str()) && !supported.contains(&locale)
                    {
                        supported.push(locale);
                    }
                }
            }
        }
        if supported.is_empty() {
            supported = SUPPORTED_LOCALES
                .iter()
                .map(|locale| (*locale).to_owned())
                .collect();
        }
        let default = DEFAULT_LOCALE.to_owned();
        if !supported.contains(&default) {
            supported.push(default.clone());
        }
        tracing::debug!(count = supported.len(), "listed public website locales");
        Ok(PublicLocalesGetResponse { default, supported })
    }
}

#[derive(Deserialize, Serialize)]
struct Announcement {
    id: String,
    title_i18n: BTreeMap<String, String>,
    body_i18n: BTreeMap<String, String>,
    published_at: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
}

/// Decodes the public projection and omits invalid entries independently.
fn parse_announcements(data: Option<Value>) -> Vec<Announcement> {
    let Some(Value::Array(rows)) = data else {
        return Vec::new();
    };
    rows.into_iter()
        .filter_map(|row| match serde_json::from_value::<Announcement>(row) {
            Ok(item) if !item.id.is_empty() => Some(item),
            _ => {
                tracing::warn!("skipped invalid public announcement");
                None
            }
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Announcements;

impl Handle<PublicAnnouncementsList> for Announcements {
    type Error = JsonApiError;

    /// Returns only published and unexpired announcements, newest first.
    async fn handle(
        &self,
        request: HttpRequest,
        _: Vec<String>,
        _: PublicAnnouncementsListRequest,
    ) -> Result<Value, JsonApiError> {
        let query = web::Query::<HashMap<String, String>>::from_query(request.query_string())
            .map_err(|_| JsonApiError::invalid_fields(&[("query", "invalid")]))?;
        if query.contains_key("sort") {
            return Err(JsonApiError::invalid_fields(&[("sort", "not_allowed")]));
        }
        let params = PageParams::<CreatedAtOnly>::parse(&query)?;
        let page = i32::try_from(params.page)
            .map_err(|_| JsonApiError::invalid_fields(&[("page", "out_of_range")]))?;
        let mut records = runtime(&request)?.announcements().await?;
        let now = Utc::now();
        records.retain(|item| {
            item.published_at <= now && item.expires_at.is_none_or(|expires| expires > now)
        });
        records.sort_by(|left, right| {
            right
                .published_at
                .cmp(&left.published_at)
                .then(left.id.cmp(&right.id))
        });
        records.truncate(MAX_ANNOUNCEMENTS);
        let total = records.len() as i64;
        let page_size = params.page_size as i32;
        let offset = usize::try_from(params.offset()).unwrap_or(usize::MAX);
        let items: Vec<_> = records
            .into_iter()
            .skip(offset)
            .take(page_size as usize)
            .collect();
        tracing::debug!(
            page,
            page_size,
            total,
            "listed public website announcements"
        );
        Ok(json!(PagedResponse::new(
            success_message(),
            items,
            page,
            page_size,
            total
        )))
    }
}
