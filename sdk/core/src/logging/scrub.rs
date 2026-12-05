//! Redaction for the textual portion of a native SDK trace event.

use regex::Regex;
use std::sync::LazyLock;

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (r#"(?i)\b(?:bearer|basic)\s+[^\s"',;)\]}]+"#, "<redacted>"),
        (r"(?i)\b(?:mpat|mprt|mplt|mpmt|mpdv|mpcr|mphu|mpac|hk)_[a-z0-9_.~+/-]+", "<redacted>"),
        (r#"(?i)\b(?:authorization|host[_-]user[_-]token|code[_-]verifier|host[_-]secret|password|otp|sign(?:ature)?|x[_-](?:host|device)[_-]sign|access[_-]token|refresh[_-]token|cookie)["']?\s*[=:]\s*(?:"[^"]*"|'[^']*'|[^\s&,;"'<>]+)"#, "<redacted>"),
        (r#"(?i)\b(?:https?|wss?)://[^\s"'<>]+"#, "<redacted-url>"),
        (r"(?i)[a-z0-9.!#$%&'*+/=?^_`{|}~-]+@[a-z0-9.-]+\.[a-z]{2,}", "<redacted-email>"),
        (r#"["'](?:[a-zA-Z]:[\\/]|/)[^"'\r\n]+["']"#, "difile://…"),
        (r#"(^|[\s=(\[])\s*(?:[a-zA-Z]:[\\/]|/)[^\s"'<>]+"#, "${1}difile://…"),
    ]
    .into_iter()
    .map(|(pattern, replacement)| (Regex::new(pattern).expect("SDK redaction expression"), replacement))
    .collect()
});

static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\+?\(?[0-9][0-9(). -]{6,25}[0-9]").expect("SDK phone expression")
});

/// Masks credentials, contacts and local paths, then normalizes each event to one line.
pub(super) fn sanitize(text: &str) -> String {
    if uuid::Uuid::parse_str(text.trim_matches('"')).is_ok() {
        return text.to_owned();
    }
    let mut output = text.to_owned();
    for (pattern, replacement) in PATTERNS.iter() {
        output = pattern.replace_all(&output, *replacement).into_owned();
    }
    PHONE
        .replace_all(&output, |captures: &regex::Captures<'_>| {
            let candidate = &captures[0];
            if candidate.bytes().filter(u8::is_ascii_digit).count() >= 10 {
                "<redacted-phone>".to_owned()
            } else {
                candidate.to_owned()
            }
        })
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    /// Keeps Unicode whitespace, word boundaries and UTF-8 secret values in the redaction contract.
    #[test]
    fn should_preserve_unicode_redaction_boundaries() {
        assert_eq!(sanitize("Bearer\u{2003}secret-value"), "<redacted>");
        assert_eq!(sanitize("HOST_SECRET\u{2002}=\u{2003}'秘密'"), "<redacted>");
        assert_eq!(sanitize("πbearer token"), "πbearer token");
        assert_eq!(sanitize("附件 \"/tmp/工作目录\""), "附件 difile://…");
        assert_eq!(sanitize("name@example.test"), "<redacted-email>");
    }
}
