//! Response language negotiation (`api-conventions.md` §7, `http-surface` spec「语言协商」).
//!
//! Order: `?lang=` → user preference `users.locale` → `Accept-Language` → tenant default →
//! platform default `zh-CN`. Each source counts only when it resolves to a supported locale.

use super::DEFAULT_LOCALE;

/// Inputs of one negotiation; absent sources are `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleSources {
    /// Value of the `lang` query parameter.
    pub query: Option<String>,
    /// `users.locale` of the authenticated user (filled after Auth).
    pub user: Option<String>,
    /// Raw `Accept-Language` header.
    pub accept_language: Option<String>,
    /// Tenant default locale (filled after tenant resolution).
    pub tenant_default: Option<String>,
}

/// Picks the response locale from `sources`, choosing only from `supported`.
pub fn negotiate_locale(sources: &LocaleSources, supported: &[&str]) -> String {
    let picked = sources
        .query
        .as_deref()
        .and_then(|l| match_tag(l, supported))
        .or_else(|| {
            sources
                .user
                .as_deref()
                .and_then(|l| match_tag(l, supported))
        })
        .or_else(|| {
            sources
                .accept_language
                .as_deref()
                .and_then(|h| match_accept_language(h, supported))
        })
        .or_else(|| {
            sources
                .tenant_default
                .as_deref()
                .and_then(|l| match_tag(l, supported))
        })
        .unwrap_or_else(|| DEFAULT_LOCALE.to_string());
    tracing::debug!(?sources, locale = %picked, "locale negotiated");
    picked
}

/// Matches one language tag: exact (case-insensitive) first, then by primary subtag (`ja` → `ja-JP`).
pub fn match_tag(tag: &str, supported: &[&str]) -> Option<String> {
    let tag = tag.trim();
    if tag.is_empty() || tag == "*" {
        return None;
    }
    if let Some(exact) = supported.iter().find(|s| s.eq_ignore_ascii_case(tag)) {
        return Some(exact.to_string());
    }
    let primary = tag.split(['-', '_']).next().unwrap_or("");
    supported
        .iter()
        .find(|s| {
            s.split('-')
                .next()
                .is_some_and(|p| p.eq_ignore_ascii_case(primary))
        })
        .map(|s| s.to_string())
}

/// Best supported locale from an `Accept-Language` header, honouring `q` weights (RFC 9110 §12.5.4).
pub fn match_accept_language(header: &str, supported: &[&str]) -> Option<String> {
    let mut ranges: Vec<(f32, usize, &str)> = header
        .split(',')
        .enumerate()
        .filter_map(|(idx, part)| {
            let mut pieces = part.split(';');
            let tag = pieces.next()?.trim();
            let q = pieces
                .filter_map(|p| p.trim().strip_prefix("q="))
                .find_map(|v| v.trim().parse::<f32>().ok())
                .unwrap_or(1.0);
            (q > 0.0 && !tag.is_empty()).then_some((q, idx, tag))
        })
        .collect();
    // Higher q first; equal q keeps header order.
    ranges.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    ranges
        .iter()
        .find_map(|(_, _, tag)| match_tag(tag, supported))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SUPPORTED: &[&str] = &["zh-CN", "en-US", "ja-JP"];

    #[test]
    fn match_tag_handles_case_primary_and_wildcard() {
        assert_eq!(match_tag("EN-us", SUPPORTED).as_deref(), Some("en-US"));
        assert_eq!(match_tag("ja", SUPPORTED).as_deref(), Some("ja-JP"));
        assert_eq!(match_tag("zh_TW", SUPPORTED).as_deref(), Some("zh-CN"));
        assert_eq!(match_tag("*", SUPPORTED), None);
        assert_eq!(match_tag("", SUPPORTED), None);
        assert_eq!(match_tag("fr-FR", SUPPORTED), None);
    }

    #[test]
    fn accept_language_honours_q_weights() {
        assert_eq!(
            match_accept_language("en;q=0.5, ja-JP;q=0.9", SUPPORTED).as_deref(),
            Some("ja-JP")
        );
        assert_eq!(
            match_accept_language("fr-FR, de;q=0.8, en;q=0.1", SUPPORTED).as_deref(),
            Some("en-US")
        );
        assert_eq!(match_accept_language("en;q=0", SUPPORTED), None);
        assert_eq!(match_accept_language(",,", SUPPORTED), None);
    }

    #[test]
    fn empty_sources_fall_back_to_platform_default() {
        assert_eq!(
            negotiate_locale(&LocaleSources::default(), SUPPORTED),
            DEFAULT_LOCALE
        );
    }

    #[test]
    fn supported_list_restricts_choice() {
        let sources = LocaleSources {
            query: Some("ja-JP".into()),
            ..Default::default()
        };
        assert_eq!(negotiate_locale(&sources, &["zh-CN", "en-US"]), "zh-CN");
    }
}
