//! Redaction for the textual portion of a native SDK trace event.

use regex::Regex;
use std::borrow::Cow;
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
    let mut output = Cow::Borrowed(text);
    for (pattern, replacement) in PATTERNS.iter() {
        if let Cow::Owned(redacted) = pattern.replace_all(output.as_ref(), *replacement) {
            output = Cow::Owned(redacted);
        }
    }
    let mut normalized = String::with_capacity(output.len());
    let normalize = |character: char| {
        if character.is_control() {
            ' '
        } else {
            character
        }
    };
    let mut copied_until = 0;
    for candidate in PHONE.find_iter(output.as_ref()) {
        let digit_count = candidate
            .as_str()
            .bytes()
            .filter(u8::is_ascii_digit)
            .count();
        if digit_count < 10 {
            continue;
        }
        let preceding = &output[copied_until..candidate.start()];
        normalized.extend(preceding.chars().map(normalize));
        normalized.push_str("<redacted-phone>");
        copied_until = candidate.end();
    }
    normalized.extend(output[copied_until..].chars().map(normalize));
    normalized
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

    /// Keeps short numeric identifiers while masking phone spans and normalizing control characters.
    #[test]
    fn should_normalize_between_phone_and_credential_redactions() {
        assert_eq!(
            sanitize("编号 12-3456-78;\t电话 +1 (202) 555-0123\nBearer\u{2003}fixture"),
            "编号 12-3456-78; 电话 <redacted-phone> <redacted>"
        );
    }
}
