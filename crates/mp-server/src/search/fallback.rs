//! Tenant-scoped PostgreSQL keyword search for console requests.

use std::time::Instant;

use diesel::{
    sql_query,
    sql_types::{BigInt, Jsonb, Text, Uuid as SqlUuid},
    QueryableByName, RunQueryDsl,
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    db::DbPool, errors::ErrorCode, repository::diesel_impl::TenantTx, search_index::IndexKind,
};

use super::models::SearchResponse;

const MAX_PAGE_SIZE: i32 = 20;

const SEARCH_SQL: &str = r#"
WITH conditions AS (
    SELECT * FROM jsonb_to_recordset($4) AS c(field text, candidates text[])
), matched AS (
    SELECT m.id, m.tenant_id, m.org_id, m.app_id, m.app_alias, m.name,
           m.category, m.state, m.listing, m.updated_at,
           greatest(public.similarity(m.name, $2), public.similarity(m.app_alias, $2),
                    translation.score) AS score
    FROM mp_miniapp.miniapp m
    LEFT JOIN LATERAL (
        SELECT max(public.similarity(i.name, $2)) AS score
        FROM mp_miniapp.miniapp_i18n i
        WHERE i.miniapp_id = m.id AND i.name ILIKE $3 ESCAPE E'\\'
    ) translation ON true
    WHERE m.tenant_id = $1 AND m.state <> 'tombstoned'
      AND (m.name ILIKE $3 ESCAPE E'\\' OR m.app_alias ILIKE $3 ESCAPE E'\\' OR m.app_id = $2
           OR translation.score IS NOT NULL)
      AND NOT EXISTS (
          SELECT 1 FROM conditions c
          WHERE NOT COALESCE(CASE c.field
              WHEN 'listing' THEN m.listing = ANY(c.candidates)
              WHEN 'category' THEN m.category = ANY(c.candidates)
              WHEN 'state' THEN m.state = ANY(c.candidates)
              WHEN 'org_id' THEN m.org_id::text = ANY(c.candidates)
              WHEN 'host_app_ids' THEN EXISTS (
                  SELECT 1 FROM mp_release.miniapp_host_binding b
                  WHERE b.tenant_id = m.tenant_id AND b.miniapp_id = m.id
                    AND b.state = 'approved' AND b.host_app_id::text = ANY(c.candidates)
              )
          END, false)
      )
), page AS (
    SELECT * FROM matched ORDER BY score DESC, updated_at DESC, id LIMIT $5 OFFSET $6
)
SELECT (SELECT count(*) FROM matched) AS total_hits,
       COALESCE(jsonb_agg(
           (to_jsonb(page) - 'score') ||
               jsonb_build_object('updated_at', floor(extract(epoch FROM updated_at))::bigint)
           ORDER BY score DESC, updated_at DESC, id
       ), '[]'::jsonb) AS hits
FROM page
"#;

const VERSIONS_SQL: &str = r#"
WITH conditions AS (
    SELECT * FROM jsonb_to_recordset($4) AS c(field text, candidates text[])
), matched AS (
    SELECT v.id, v.tenant_id, a.org_id, a.app_id, v.version_name, v.updated_at,
           greatest(public.similarity(v.version_name, $2), public.similarity(a.name, $2)) AS score
    FROM mp_miniapp.miniapp_version v
    JOIN mp_miniapp.miniapp a ON a.tenant_id = v.tenant_id AND a.id = v.miniapp_id
    WHERE v.tenant_id = $1 AND a.state <> 'tombstoned'
      AND (v.version_name ILIKE $3 ESCAPE E'\\' OR a.name ILIKE $3 ESCAPE E'\\')
      AND NOT EXISTS (
          SELECT 1 FROM conditions c
          WHERE NOT COALESCE(c.field = 'org_id' AND a.org_id::text = ANY(c.candidates), false)
      )
), page AS MATERIALIZED (
    SELECT * FROM matched ORDER BY score DESC, updated_at DESC, id LIMIT $5 OFFSET $6
), release_codes AS (
    SELECT r.tenant_id, r.version_id, max(r.version_code) AS version_code
    FROM mp_release.release r JOIN page p ON r.tenant_id = p.tenant_id AND r.version_id = p.id
    GROUP BY r.tenant_id, r.version_id
)
SELECT (SELECT count(*) FROM matched) AS total_hits,
       COALESCE(jsonb_agg(jsonb_build_object(
           'id', id, 'app_id', app_id, 'version_name', version_name, 'org_id', org_id,
           'version_code', release_codes.version_code
       ) ORDER BY score DESC, updated_at DESC, id), '[]'::jsonb) AS hits
FROM page
LEFT JOIN release_codes ON release_codes.tenant_id = page.tenant_id AND release_codes.version_id = page.id
"#;

const ORGS_SQL: &str = r#"
WITH conditions AS (
    SELECT * FROM jsonb_to_recordset($4) AS c(field text, candidates text[])
), matched AS (
    SELECT id, org_ref, name, updated_at,
           greatest(public.similarity(name, $2), public.similarity(org_ref, $2)) AS score
    FROM mp_developer.developer_org
    WHERE tenant_id = $1 AND state <> 'tombstoned'
      AND (name ILIKE $3 ESCAPE E'\\' OR org_ref ILIKE $3 ESCAPE E'\\')
      AND NOT EXISTS (SELECT 1 FROM conditions)
), page AS (
    SELECT * FROM matched ORDER BY score DESC, updated_at DESC, id LIMIT $5 OFFSET $6
)
SELECT (SELECT count(*) FROM matched) AS total_hits,
       COALESCE(jsonb_agg(jsonb_build_object('org_ref', org_ref, 'name', name)
                         ORDER BY score DESC, updated_at DESC, id), '[]'::jsonb) AS hits
FROM page
"#;

#[derive(QueryableByName)]
struct Page {
    #[diesel(sql_type = BigInt)]
    total_hits: i64,
    #[diesel(sql_type = Jsonb)]
    hits: Value,
}

/// Queries the bounded page under the runtime role with a transaction-local tenant.
pub(super) async fn keyword(
    pool: &DbPool,
    kind: IndexKind,
    tenant_id: Uuid,
    query: String,
    conditions: Value,
    page: i32,
    per_page: i32,
) -> Result<SearchResponse, ErrorCode> {
    let started = Instant::now();
    let per_page = per_page.min(MAX_PAGE_SIZE);
    let offset = i64::from(page - 1) * i64::from(per_page);
    let pattern = contains_literal(&query);
    let pool = pool.clone();
    let sql = match kind {
        IndexKind::MiniApps => SEARCH_SQL,
        IndexKind::Versions => VERSIONS_SQL,
        IndexKind::Orgs => ORGS_SQL,
    };

    let result = tokio::task::spawn_blocking(move || {
        let mut conn = pool.get().map_err(|_| ErrorCode::SearchUnavailable)?;
        TenantTx::run_with(&mut conn, tenant_id, |db| {
            sql_query(sql)
                .bind::<SqlUuid, _>(tenant_id)
                .bind::<Text, _>(query)
                .bind::<Text, _>(pattern)
                .bind::<Jsonb, _>(conditions)
                .bind::<BigInt, _>(i64::from(per_page))
                .bind::<BigInt, _>(offset)
                .get_result::<Page>(db)
        })
        .map_err(|_: diesel::result::Error| ErrorCode::SearchUnavailable)
    })
    .await
    .map_err(|_| ErrorCode::SearchUnavailable)
    .and_then(|result| result);
    tracing::debug!(
        %tenant_id,
        index = kind.as_str(),
        page,
        per_page,
        total_hits = result.as_ref().ok().map(|page| page.total_hits),
        "completed PostgreSQL search fallback"
    );
    let Page { total_hits, hits } = result?;

    Ok(SearchResponse {
        hits: serde_json::from_value(hits).map_err(|_| ErrorCode::SearchUnavailable)?,
        total_hits: usize::try_from(total_hits).map_err(|_| ErrorCode::SearchUnavailable)?,
        page: page as usize,
        per_page: per_page as usize,
        took_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        highlights: None,
        vector_scores: None,
    })
}

/// Escapes the LIKE metacharacters before adding the two substring wildcards.
fn contains_literal(query: &str) -> String {
    let mut pattern = String::with_capacity(query.len() + 2);
    pattern.push('%');
    for ch in query.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}
