//! Sensitive value scrubber for logs and trace attributes.

const REDACTED: &str = "<redacted>";

pub fn scrub_sensitive(input: &str) -> String {
    let mut output = input.to_string();
    output = scrub_authorization(&output);
    output = scrub_key_value_secrets(&output);
    output = scrub_phone_numbers(&output);
    scrub_emails(&output)
}

fn scrub_authorization(input: &str) -> String {
    let parts = input.split_whitespace().collect::<Vec<_>>();
    let mut output = input.to_string();
    let mut index = 0;
    while index < parts.len() {
        if parts[index].eq_ignore_ascii_case("authorization:")
            || parts[index].eq_ignore_ascii_case("authorization")
        {
            if let Some(next) = parts.get(index + 1) {
                output = output.replace(
                    &format!("{} {}", parts[index], next),
                    &format!("{} {}", parts[index], REDACTED),
                );
            }
            if let (Some(scheme), Some(value)) = (parts.get(index + 1), parts.get(index + 2)) {
                if scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic") {
                    output = output.replace(
                        &format!("{} {} {}", parts[index], scheme, value),
                        &format!("{} {}", parts[index], REDACTED),
                    );
                    output = output.replace(value, REDACTED);
                }
            }
        }
        index += 1;
    }
    output
}

fn scrub_key_value_secrets(input: &str) -> String {
    input
        .split_whitespace()
        .map(|part| {
            if let Some((key, _value)) = part.split_once('=') {
                let lower = key.to_ascii_lowercase();
                if lower.contains("token")
                    || lower.contains("password")
                    || lower.contains("secret")
                    || lower.contains("key")
                {
                    return format!("{key}={REDACTED}");
                }
            }
            part.to_string()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn scrub_phone_numbers(input: &str) -> String {
    input
        .split_whitespace()
        .map(|part| {
            let digits = part.chars().filter(|ch| ch.is_ascii_digit()).count();
            if digits >= 11 && part.chars().all(|ch| ch.is_ascii_digit()) {
                REDACTED.to_string()
            } else if let Some((key, value)) = part.split_once('=') {
                if value.chars().filter(|ch| ch.is_ascii_digit()).count() >= 11 {
                    format!("{key}={REDACTED}")
                } else {
                    part.to_string()
                }
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn scrub_emails(input: &str) -> String {
    input
        .split_whitespace()
        .map(|part| {
            if let Some((key, value)) = part.split_once('=') {
                if looks_like_email(value) {
                    return format!("{key}={REDACTED}");
                }
            }
            if looks_like_email(part) {
                REDACTED.to_string()
            } else {
                part.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_like_email(value: &str) -> bool {
    let trimmed = value.trim_matches(|ch: char| matches!(ch, ',' | ';' | ')' | '('));
    trimmed.contains('@') && trimmed.contains('.')
}
