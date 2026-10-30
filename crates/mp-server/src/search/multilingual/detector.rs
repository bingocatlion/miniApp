#[cfg(feature = "whatlang")]
#[allow(unused_imports)]
use std::str::FromStr;
#[cfg(feature = "whatlang")]
use whatlang::{detect, Lang};

pub fn detect_language(text: &str) -> Option<String> {
    #[cfg(feature = "whatlang")]
    {
        detect(text).map(|info| info.lang().code().to_string())
    }
    #[cfg(not(feature = "whatlang"))]
    {
        let _ = text; // suppress unused warning
        None
    }
}
