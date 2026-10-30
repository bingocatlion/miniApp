/// Escapes user-controlled text for use inside a SQL `LIKE` contains pattern.
///
/// The returned string is safe to combine with leading/trailing `%` wildcards
/// and `.escape('\\')` so `%`, `_`, and `\` are treated as literal characters.
pub fn escape_like_contains_pattern(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '%' => escaped.push_str("\\%"),
            '_' => escaped.push_str("\\_"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::escape_like_contains_pattern;

    #[test]
    fn escapes_wildcards_and_escape_characters() {
        assert_eq!(
            escape_like_contains_pattern(r#"50%_off\sale"#),
            r#"50\%\_off\\sale"#
        );
    }

    #[test]
    fn leaves_plain_text_unchanged() {
        assert_eq!(escape_like_contains_pattern("OpenAI"), "OpenAI");
    }
}
