use crate::search::models::MultilingualTokenizer;

pub fn get_tokenizer_name(tokenizer: MultilingualTokenizer) -> &'static str {
    match tokenizer {
        MultilingualTokenizer::Unicode => "unicode",
        MultilingualTokenizer::Icu => "icu",
        MultilingualTokenizer::Ngram => "ngram",
        MultilingualTokenizer::Whitespace => "whitespace",
    }
}
