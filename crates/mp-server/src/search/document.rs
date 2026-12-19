//! Converts PostgreSQL projection rows into search documents and deletion intents.

use std::collections::{btree_map::Entry, BTreeMap};

use chrono::{DateTime, Utc};
#[cfg(feature = "diesel-backend")]
use diesel::sql_types::{Array, BigInt, Bool, Nullable, Text, Timestamptz, Uuid as SqlUuid};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use super::{
    error::{SearchError, SearchResult},
    multilingual::locale_language,
};

const MAX_DESCRIPTION_CHARS: usize = 2000;
const MAX_DOCUMENT_BYTES: usize = 64 * 1024;

/// Mini-app projection row with release, host binding and usage fields supplied by the reader.
#[derive(Serialize)]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
pub struct MiniAppRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub tenant_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub app_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub app_alias: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub org_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub description: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub category: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Array<Text>))]
    pub tags: Vec<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Array<SqlUuid>))]
    pub host_app_ids: Vec<Uuid>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub listing: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub state: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub version_name: Option<String>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<BigInt>))]
    pub version_code: Option<i64>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = BigInt))]
    pub launch_30d: i64,
    #[serde(with = "chrono::serde::ts_seconds")]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Timestamptz))]
    pub updated_at: DateTime<Utc>,
}

/// Translated name and description from `miniapp_i18n` for the selected mini-app.
#[derive(Deserialize)]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
pub struct MiniAppTranslationRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub locale: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub name: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub description: Option<String>,
}

/// Search-engine representation of a mini-app projection.
#[derive(Serialize)]
struct MiniAppDoc {
    #[serde(flatten)]
    row: MiniAppRow,
    #[serde(flatten)]
    localized: BTreeMap<String, String>,
    generation: i64,
}

/// Version projection row joined to its parent mini-app.
#[derive(Serialize)]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
pub struct VersionRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub tenant_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub miniapp_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub org_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub app_id: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub app_name: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub version_name: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<BigInt>))]
    pub version_code: Option<i64>,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub state: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = BigInt))]
    pub submitted_by: i64,
    #[serde(with = "chrono::serde::ts_seconds_option")]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Timestamptz>))]
    pub submitted_at: Option<DateTime<Utc>>,
    #[serde(with = "chrono::serde::ts_seconds")]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Timestamptz))]
    pub updated_at: DateTime<Utc>,
    #[serde(skip)]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Bool))]
    pub app_tombstoned: bool,
}

/// Organization projection row with its owner's display name and public company field.
#[derive(Serialize)]
#[cfg_attr(feature = "diesel-backend", derive(diesel::QueryableByName))]
pub struct OrgRow {
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = SqlUuid))]
    pub tenant_id: Uuid,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub org_ref: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub name: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub state: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Text))]
    pub owner_name: String,
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Nullable<Text>))]
    pub company: Option<String>,
    #[serde(with = "chrono::serde::ts_seconds")]
    #[cfg_attr(feature = "diesel-backend", diesel(sql_type = Timestamptz))]
    pub updated_at: DateTime<Utc>,
}

/// Search-engine representation of a mini-app version.
#[derive(Serialize)]
struct VersionDoc {
    #[serde(flatten)]
    row: VersionRow,
    generation: i64,
}

/// Search-engine representation of a developer organization.
#[derive(Serialize)]
struct OrgDoc {
    #[serde(flatten)]
    row: OrgRow,
    generation: i64,
}

/// Engine-neutral operation produced by a successful projection.
#[derive(Debug, PartialEq)]
pub enum DocumentChange {
    Upsert { id: Uuid, document: Value },
    Delete { id: Uuid },
}

/// Shapes documents for the tenant indexes before they reach an engine.
pub struct DocBuilder;

impl DocBuilder {
    /// Projects a mini-app and the translations selected by the configured locale order.
    pub fn miniapp(
        mut row: MiniAppRow,
        translations: &[MiniAppTranslationRow],
        locales: &[String],
        generation: i64,
    ) -> SearchResult<DocumentChange> {
        if row.state == "tombstoned" {
            return Ok(DocumentChange::Delete { id: row.id });
        }
        if let Some(description) = &mut row.description {
            let bounded_len = truncate_description(description).len();
            description.truncate(bounded_len);
        }
        let mut localized = BTreeMap::new();
        for locale in locales {
            let language = locale_language(locale)?;
            let Some(translation) = translations
                .iter()
                .find(|translation| translation.locale.eq_ignore_ascii_case(locale))
            else {
                continue;
            };
            if let Entry::Vacant(name) = localized.entry(format!("name_{language}")) {
                name.insert(translation.name.clone());
                if let Some(description) = &translation.description {
                    localized.insert(
                        format!("description_{language}"),
                        truncate_description(description).into(),
                    );
                }
            }
        }
        upsert(
            row.id,
            MiniAppDoc {
                row,
                localized,
                generation,
            },
        )
    }

    /// Projects a version row from the mini-app repository.
    pub fn version(row: VersionRow, generation: i64) -> SearchResult<DocumentChange> {
        if row.app_tombstoned {
            return Ok(DocumentChange::Delete { id: row.id });
        }
        upsert(row.id, VersionDoc { row, generation })
    }

    /// Projects an organization row from the developer repository.
    pub fn org(row: OrgRow, generation: i64) -> SearchResult<DocumentChange> {
        if row.state == "tombstoned" {
            return Ok(DocumentChange::Delete { id: row.id });
        }
        upsert(row.id, OrgDoc { row, generation })
    }
}

/// Returns at most 2000 Unicode characters without splitting UTF-8.
fn truncate_description(description: &str) -> &str {
    description
        .char_indices()
        .nth(MAX_DESCRIPTION_CHARS)
        .map_or(description, |(byte, _)| &description[..byte])
}

/// Serializes a document within the engine wire budget while preserving its original identity.
fn upsert(id: Uuid, document: impl Serialize) -> SearchResult<DocumentChange> {
    let mut document = serde_json::to_value(document)
        .map_err(|error| SearchError::SerializationError(error.to_string()))?;
    let original_bytes = json_bytes(&document)?;
    let actual_bytes = if original_bytes > MAX_DOCUMENT_BYTES {
        fit_descriptions(&mut document, original_bytes)?
    } else {
        original_bytes
    };
    tracing::debug!(%id, original_bytes, actual_bytes, "measured search projection document");
    if actual_bytes > MAX_DOCUMENT_BYTES {
        return Err(SearchError::DocumentTooLarge {
            actual_bytes,
            max_bytes: MAX_DOCUMENT_BYTES,
        });
    }
    Ok(DocumentChange::Upsert { id, document })
}

/// Reduces localized descriptions before the default description, keeping other fields intact.
fn fit_descriptions(document: &mut Value, mut bytes: usize) -> SearchResult<usize> {
    let Some(fields) = document.as_object_mut() else {
        return Ok(bytes);
    };
    let mut description_keys: Vec<_> = fields
        .iter()
        .filter(|(key, value)| {
            (key.as_str() == "description" || key.starts_with("description_")) && value.is_string()
        })
        .map(|(key, _)| key.clone())
        .collect();
    description_keys.sort_unstable();
    for key in description_keys.into_iter().rev() {
        let text = fields[&key]
            .as_str()
            .expect("description keys identify strings");
        let allowance = json_bytes(text)?.saturating_sub(bytes - MAX_DOCUMENT_BYTES);
        // The encoded string needs two bytes for its quotes alone.
        if allowance <= 2 {
            fields.remove(&key);
        } else {
            let shortened = prefix_fitting_json(text, allowance);
            fields.insert(key, Value::String(shortened.into()));
        }
        bytes = json_bytes(fields)?;
        if bytes <= MAX_DOCUMENT_BYTES {
            break;
        }
    }
    Ok(bytes)
}

/// Finds the longest UTF-8 prefix whose JSON string, including its quotes, fits the allowance.
fn prefix_fitting_json(text: &str, allowance: usize) -> &str {
    let boundaries: Vec<_> = text
        .char_indices()
        .map(|(byte, _)| byte)
        .chain(std::iter::once(text.len()))
        .collect();
    let fitting = boundaries.partition_point(|&byte| {
        serde_json::to_vec(&text[..byte])
            .expect("strings can be encoded as JSON")
            .len()
            <= allowance
    });
    &text[..boundaries[fitting.saturating_sub(1)]]
}

/// Measures the same compact JSON encoding used by the search adapters.
fn json_bytes(value: &(impl Serialize + ?Sized)) -> SearchResult<usize> {
    serde_json::to_vec(value)
        .map(|json| json.len())
        .map_err(|error| SearchError::SerializationError(error.to_string()))
}

#[cfg(test)]
mod tests;
