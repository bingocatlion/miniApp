/// Returns a search language suffix when the query provides a reliable signal.
pub fn detect_language(text: &str) -> Option<String> {
    use whatlang::Lang;

    let info = whatlang::detect(text)?;
    let lang = info.lang();
    // The detector treats Han without kana as Mandarin. Recognize common Japanese forms.
    if lang == Lang::Cmn
        && text
            .chars()
            .any(|ch| matches!(ch, '気' | '駅' | '沢' | '辺' | '込' | '峠'))
    {
        return Some("ja".into());
    }
    if !info.is_reliable() && lang != Lang::Jpn {
        return None;
    }
    let suffix = match lang {
        Lang::Cmn => "zh",
        Lang::Eng => "en",
        Lang::Jpn => "ja",
        other => other.code(),
    };
    Some(suffix.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Japanese query in the search contract must use the Japanese field suffix.
    #[test]
    fn recognizes_japanese_weather_query_without_kana() {
        assert_eq!(detect_language("天気").as_deref(), Some("ja"));
    }

    /// Mandarin, kana, and queries without words retain their expected behavior.
    #[test]
    fn keeps_mandarin_and_reports_missing_language_signals() {
        assert_eq!(detect_language("天气").as_deref(), Some("zh"));
        assert_eq!(detect_language("ひらがな").as_deref(), Some("ja"));
        assert_eq!(detect_language("123").as_deref(), None);
    }
}
