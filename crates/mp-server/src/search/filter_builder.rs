//! Typed tenant-scoped search filters.

use serde::Serialize;
use uuid::Uuid;

use crate::errors::ErrorCode;

#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
use super::error::{SearchError, SearchResult};
use super::{
    config::SearchBackend,
    filter_safety::{validate_generated_filter, MAX_FILTER_LEN},
};

/// Additional fields available to a tenant-scoped search.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AllowedField {
    HostAppIds,
    Listing,
    Category,
    State,
    OrgId,
}

impl AllowedField {
    /// Returns the only engine field name the public value can address.
    const fn as_str(self) -> &'static str {
        match self {
            Self::HostAppIds => "host_app_ids",
            Self::Listing => "listing",
            Self::Category => "category",
            Self::State => "state",
            Self::OrgId => "org_id",
        }
    }
}

/// Builds a search predicate starting from the verified tenant.
#[derive(Debug, Clone, Serialize)]
pub struct FilterBuilder {
    tenant: Uuid,
    predicates: Vec<(AllowedField, Values)>,
}

#[derive(Debug, Clone, Serialize)]
enum Values {
    Equal(String),
    AnyOf(Vec<String>),
}

impl FilterBuilder {
    /// Starts a filter for the tenant obtained from the request context.
    pub fn new(tenant: Uuid) -> Self {
        Self {
            tenant,
            predicates: Vec::new(),
        }
    }

    /// Returns the verified tenant used for index and transaction routing.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn tenant_id(&self) -> Uuid {
        self.tenant
    }

    /// Encodes conditions for the PostgreSQL query's bound predicate parameter.
    #[cfg(feature = "diesel-backend")]
    pub(super) fn postgres_conditions(&self) -> serde_json::Value {
        serde_json::Value::Array(
            self.predicates
                .iter()
                .map(|(field, values)| {
                    let candidates = match values {
                        Values::Equal(value) => std::slice::from_ref(value),
                        Values::AnyOf(values) => values.as_slice(),
                    };
                    serde_json::json!({ "field": field.as_str(), "candidates": candidates })
                })
                .collect(),
        )
    }

    /// Adds an equality condition on an allowed document field.
    pub fn and_eq(mut self, field: AllowedField, value: &str) -> Result<Self, ErrorCode> {
        validate_value(value)?;
        self.predicates.push((field, Values::Equal(value.into())));
        Ok(self)
    }

    /// Adds a condition matching any of the supplied values in one allowed field.
    pub fn and_any_of(mut self, field: AllowedField, values: &[&str]) -> Result<Self, ErrorCode> {
        if values.is_empty() {
            return Err(ErrorCode::InvalidParams);
        }
        let mut bytes = 0;
        for value in values {
            validate_value(value)?;
            bytes += value.len() + 1;
            if bytes > MAX_FILTER_LEN {
                return Err(ErrorCode::InvalidParams);
            }
        }
        self.predicates.push((
            field,
            Values::AnyOf(values.iter().copied().map(str::to_owned).collect()),
        ));
        Ok(self)
    }

    /// Produces the tenant-first expression in the actual engine's syntax.
    pub fn build(&self, backend: SearchBackend) -> Result<String, ErrorCode> {
        let tenant = self.tenant.to_string();
        let separator = match backend {
            SearchBackend::Typesense => " && ",
            SearchBackend::Meilisearch => " AND ",
        };
        let mut filter = String::from("tenant_id");
        append_equality(&mut filter, &tenant, backend);
        for (field, values) in &self.predicates {
            filter.push_str(separator);
            filter.push_str(field.as_str());
            match values {
                Values::Equal(value) => append_equality(&mut filter, value, backend),
                Values::AnyOf(values) => append_alternatives(&mut filter, values, backend),
            }
            if filter.len() > MAX_FILTER_LEN {
                return Err(ErrorCode::InvalidParams);
            }
        }
        validate_generated_filter(&filter).map_err(|_| ErrorCode::InvalidParams)?;
        Ok(filter)
    }

    /// Combines the filters for the two branches of a hybrid request.
    #[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
    pub(crate) fn intersect(mut self, other: Self) -> SearchResult<Self> {
        if self.tenant != other.tenant {
            return Err(SearchError::InvalidFilter);
        }
        self.predicates.extend(other.predicates);
        Ok(self)
    }
}

/// Checks the permitted value alphabet without interpreting the value as syntax.
fn validate_value(value: &str) -> Result<(), ErrorCode> {
    if value.is_empty()
        || value.len() > MAX_FILTER_LEN
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(ErrorCode::InvalidParams);
    }
    Ok(())
}

/// Appends equality using the engine's string condition syntax.
fn append_equality(filter: &mut String, value: &str, backend: SearchBackend) {
    match backend {
        SearchBackend::Typesense => {
            filter.push_str(":=");
            filter.push_str(value);
        }
        SearchBackend::Meilisearch => {
            filter.push_str(" = \"");
            filter.push_str(value);
            filter.push('"');
        }
    }
}

/// Appends a single membership clause, retaining the surrounding tenant conjunction.
fn append_alternatives(filter: &mut String, values: &[String], backend: SearchBackend) {
    let quoted = backend == SearchBackend::Meilisearch;
    filter.push_str(if quoted { " IN [" } else { ":=[" });
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            filter.push(',');
        }
        if quoted {
            filter.push('"');
        }
        filter.push_str(value);
        if quoted {
            filter.push('"');
        }
    }
    filter.push(']');
}

/// Compiles an optional typed filter at the engine boundary.
#[cfg(any(feature = "search-typesense", feature = "search-meilisearch"))]
pub(crate) fn render_filter(
    filter: Option<&FilterBuilder>,
    backend: SearchBackend,
) -> SearchResult<Option<String>> {
    let expression = filter
        .map(|filter| {
            filter
                .build(backend)
                .map_err(|_| SearchError::InvalidFilter)
        })
        .transpose()?;
    tracing::debug!(
        ?backend,
        bytes = expression.as_ref().map_or(0, String::len),
        "compiled search filter"
    );
    Ok(expression)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A category must remain a value and cannot introduce another tenant predicate.
    #[test]
    fn rejects_an_additional_tenant_expression_as_a_category() {
        assert!(matches!(
            FilterBuilder::new(Uuid::from_u128(1))
                .and_eq(AllowedField::Category, "x && tenant_id:=other"),
            Err(ErrorCode::InvalidParams)
        ));
    }

    /// Both builders prepend the tenant and emit only engine-native conjunctions.
    #[test]
    fn renders_the_tenant_first_with_all_allowed_fields() {
        let tenant = Uuid::from_u128(1);
        let builder = FilterBuilder::new(tenant)
            .and_eq(AllowedField::HostAppIds, "host_123")
            .unwrap()
            .and_eq(AllowedField::Listing, "listed")
            .unwrap()
            .and_eq(AllowedField::Category, "dev-tools")
            .unwrap()
            .and_eq(AllowedField::State, "active")
            .unwrap()
            .and_eq(AllowedField::OrgId, "org_7")
            .unwrap();
        assert_eq!(
            builder.build(SearchBackend::Typesense).unwrap(),
            format!("tenant_id:={tenant} && host_app_ids:=host_123 && listing:=listed && category:=dev-tools && state:=active && org_id:=org_7")
        );
        assert_eq!(
            builder.build(SearchBackend::Meilisearch).unwrap(),
            format!("tenant_id = \"{tenant}\" AND host_app_ids = \"host_123\" AND listing = \"listed\" AND category = \"dev-tools\" AND state = \"active\" AND org_id = \"org_7\"")
        );
    }

    /// A multi-organization scope preserves the tenant conjunction and rejects invalid alternatives.
    #[test]
    fn restricts_alternatives_to_one_allowed_field() {
        let tenant = Uuid::from_u128(1);
        let builder = FilterBuilder::new(tenant)
            .and_any_of(AllowedField::OrgId, &["org_1", "org-2"])
            .unwrap();
        assert_eq!(
            builder.build(SearchBackend::Typesense).unwrap(),
            format!("tenant_id:={tenant} && org_id:=[org_1,org-2]")
        );
        assert_eq!(
            builder.build(SearchBackend::Meilisearch).unwrap(),
            format!("tenant_id = \"{tenant}\" AND org_id IN [\"org_1\",\"org-2\"]")
        );
        assert!(matches!(
            FilterBuilder::new(tenant).and_any_of(AllowedField::OrgId, &[]),
            Err(ErrorCode::InvalidParams)
        ));
        assert!(matches!(
            FilterBuilder::new(tenant).and_any_of(AllowedField::OrgId, &["org_1", "[tenant]"]),
            Err(ErrorCode::InvalidParams)
        ));
    }

    /// Bounds the complete native filter to the same byte limit for both dialects.
    #[test]
    fn bounds_the_final_filter_including_tenant_and_delimiters() {
        let tenant = Uuid::from_u128(1);
        for backend in [SearchBackend::Typesense, SearchBackend::Meilisearch] {
            let one = FilterBuilder::new(tenant)
                .and_eq(AllowedField::Category, "a")
                .unwrap()
                .build(backend)
                .unwrap()
                .len();
            let limit = MAX_FILTER_LEN - one + 1;
            let at_limit = FilterBuilder::new(tenant)
                .and_eq(AllowedField::Category, &"a".repeat(limit))
                .unwrap()
                .build(backend)
                .unwrap();
            assert_eq!(at_limit.len(), MAX_FILTER_LEN);
            assert_eq!(
                FilterBuilder::new(tenant)
                    .and_eq(AllowedField::Category, &"a".repeat(limit + 1))
                    .unwrap()
                    .build(backend),
                Err(ErrorCode::InvalidParams),
            );
        }
    }
}
