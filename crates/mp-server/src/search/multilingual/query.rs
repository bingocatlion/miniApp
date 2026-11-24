//! Query field selection for the mini-app projection's indexed locales.

use std::collections::BTreeSet;

use super::{detector::detect_language, locale_language};
use crate::search::error::SearchResult;

#[derive(Debug, Clone)]
pub(crate) struct LocalizedQuery {
    default_language: String,
    indexed_languages: BTreeSet<String>,
}

impl LocalizedQuery {
    /// Uses the same locale list as the projection schema and the tenant's default.
    pub(crate) fn new(default_locale: &str, indexed_locales: &[String]) -> SearchResult<Self> {
        Ok(Self {
            default_language: locale_language(default_locale)?,
            indexed_languages: indexed_locales
                .iter()
                .map(|locale| locale_language(locale))
                .collect::<SearchResult<_>>()?,
        })
    }

    /// Prefers an explicit language, then detection, then the default and base fields.
    pub(crate) fn fields(&self, query: &str, explicit: Option<&str>) -> Vec<String> {
        let preferred = match explicit {
            Some(locale) => locale_language(locale).ok(),
            None => detect_language(query),
        };
        let chosen = preferred
            .as_deref()
            .filter(|language| self.indexed_languages.contains(*language))
            .unwrap_or(&self.default_language);
        let mut fields = Vec::new();
        for attribute in ["name", "description"] {
            for language in [chosen, self.default_language.as_str()] {
                if self.indexed_languages.contains(language) {
                    let field = format!("{attribute}_{language}");
                    if !fields.contains(&field) {
                        fields.push(field);
                    }
                }
            }
        }
        fields.extend(["name".into(), "description".into()]);
        tracing::debug!(
            language = chosen,
            fields = fields.len(),
            "selected localized search fields"
        );
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Explicit, inferred, missing, and non-indexed languages all select bounded fields.
    #[test]
    fn selects_preferred_fields_and_falls_back_to_the_tenant_default() {
        let locales = ["en-US", "ja-JP", "zh-CN"].map(str::to_owned);
        let preferences = LocalizedQuery::new("en-US", &locales).unwrap();
        assert_eq!(
            preferences.fields("天気", None),
            [
                "name_ja",
                "name_en",
                "description_ja",
                "description_en",
                "name",
                "description",
            ]
        );
        assert_eq!(
            preferences.fields("天気", Some("zh-CN")),
            [
                "name_zh",
                "name_en",
                "description_zh",
                "description_en",
                "name",
                "description",
            ]
        );
        for (query, explicit) in [("123", None), ("天気", Some("de-DE"))] {
            assert_eq!(
                preferences.fields(query, explicit),
                ["name_en", "description_en", "name", "description",]
            );
        }
        let base_only = LocalizedQuery::new("en-US", &[]).unwrap();
        assert_eq!(base_only.fields("123", None), ["name", "description"]);
    }
}
