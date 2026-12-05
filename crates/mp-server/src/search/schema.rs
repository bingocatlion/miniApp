//! Index layouts for the platform's tenant projections.

use std::collections::BTreeSet;

use uuid::Uuid;

use super::{
    error::SearchResult,
    models::{
        FieldDefinition, FieldMultilingualConfig, FieldType, IndexSchema, MultilingualTokenizer,
    },
    multilingual::locale_language,
};
use crate::search_index::IndexKind;

#[derive(Clone, Copy)]
enum FieldAccess {
    Stored,
    Text,
    TextFilter,
    Filter,
    Sort,
}

/// Builds the schema of a physical index for one tenant and generation.
pub fn projection_schema(
    kind: IndexKind,
    prefix: &str,
    tenant_id: Uuid,
    generation: u64,
    locales: &[String],
) -> SearchResult<IndexSchema> {
    use FieldAccess::{Filter, Sort, Stored, Text, TextFilter};
    use FieldType::{Float, Int64, String, StringArray};

    let mut fields = vec![
        field("id", String, Stored, false),
        field("tenant_id", String, Filter, false),
        field("state", String, Filter, false),
        field("updated_at", Int64, Sort, false),
        field("generation", Int64, Filter, false),
    ];
    let kind_fields: &[(&str, FieldType, FieldAccess, bool)] = match kind {
        IndexKind::MiniApps => &[
            ("app_id", String, Filter, false),
            ("app_alias", String, Text, true),
            ("org_id", String, Filter, false),
            ("name", String, Text, false),
            ("description", String, Text, true),
            ("category", String, Filter, true),
            ("tags", StringArray, Filter, false),
            ("host_app_ids", StringArray, Filter, false),
            ("listing", String, Filter, false),
            ("version_name", String, Stored, true),
            ("version_code", Int64, Stored, true),
            ("launch_30d", Int64, Sort, false),
            ("rating", Float, Stored, true),
        ],
        IndexKind::Versions => &[
            ("miniapp_id", String, Filter, false),
            ("org_id", String, Filter, false),
            ("app_id", String, Filter, false),
            ("app_name", String, Text, false),
            ("version_name", String, Text, false),
            ("version_code", Int64, Stored, true),
            ("submitted_by", Int64, Stored, false),
            ("submitted_at", Int64, Sort, true),
        ],
        IndexKind::Orgs => &[
            ("org_ref", String, TextFilter, false),
            ("name", String, Text, false),
            ("owner_name", String, Text, false),
            ("company", String, Text, true),
        ],
    };
    fields.extend(
        kind_fields
            .iter()
            .map(|&(name, kind, access, optional)| field(name, kind, access, optional)),
    );

    if kind == IndexKind::MiniApps {
        let mut languages = BTreeSet::new();
        for locale in locales {
            languages.insert(locale_language(locale)?);
        }
        for language in languages {
            for attribute in ["name", "description"] {
                let mut localized = field(&format!("{attribute}_{language}"), String, Text, true);
                localized.multilingual_config = Some(FieldMultilingualConfig {
                    language: Some(language.clone()),
                    tokenizer: MultilingualTokenizer::Icu,
                    min_gram: None,
                    max_gram: None,
                });
                fields.push(localized);
            }
        }
    }

    Ok(IndexSchema {
        name: kind.physical_name(prefix, tenant_id, generation),
        fields,
        default_sorting_field: None,
    })
}

/// Describes a projection property and its role in the engine's indexes.
fn field(
    name: &str,
    field_type: FieldType,
    access: FieldAccess,
    optional: bool,
) -> FieldDefinition {
    FieldDefinition {
        name: name.into(),
        field_type,
        searchable: matches!(access, FieldAccess::Text | FieldAccess::TextFilter),
        filterable: matches!(access, FieldAccess::Filter | FieldAccess::TextFilter),
        sortable: matches!(access, FieldAccess::Sort),
        optional,
        vector_config: None,
        multilingual_config: None,
    }
}
