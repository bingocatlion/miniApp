//! Catalog metadata for failures raised inside the SDK.

use crate::{local_error_codes::LOCAL_CODES, RetryClass};

/// Stable code, display text and recovery policy for a documented SDK-local error.
#[derive(Debug, PartialEq, Eq)]
pub struct LocalErrorInfo {
    /// Code in the SDK-local 9000–9099 namespace.
    pub code: i32,
    /// The stable localization key.
    pub error_key: &'static str,
    /// The catalog retryable flag. Replay rules depend on the operation.
    pub retryable: bool,
    /// The catalog recovery policy.
    pub retry_class: RetryClass,
    pub(crate) messages: [&'static str; 3],
}

impl LocalErrorInfo {
    /// Returns the local dictionary entry if this SDK defines the code.
    pub fn for_code(code: i32) -> Option<&'static Self> {
        let index = LOCAL_CODES
            .binary_search_by_key(&code, |entry| entry.code)
            .ok()?;
        Some(&LOCAL_CODES[index])
    }

    /// Returns the bundled display text for zh-CN, en-US or ja-JP. Unknown locales use en-US.
    pub fn message(&self, locale: &str) -> &'static str {
        let [simplified_chinese, english, japanese] = self.messages;
        match locale {
            "zh-CN" => simplified_chinese,
            "ja-JP" => japanese,
            _ => english,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SdkError;

    /// Every local rejection has the catalog fields and all bundled translations at runtime.
    #[test]
    fn sdk_local_error_contract_exposes_all_three_languages() {
        let source: serde_json::Value =
            serde_json::from_str(include_str!("../../locales/error-messages.json")).unwrap();
        assert_eq!(LOCAL_CODES.len(), source.as_object().unwrap().len());
        for info in LOCAL_CODES {
            let error = SdkError::Api {
                code: info.code,
                message: "fixture local error".into(),
            };
            assert_eq!(error.local_error(), Some(info));
            assert_eq!(error.is_retryable(), info.retryable);
            assert_eq!(RetryClass::for_code(info.code), info.retry_class);
            for locale in ["zh-CN", "en-US", "ja-JP"] {
                let expected = source[info.error_key][locale].as_str().unwrap();
                assert_eq!(
                    info.message(locale),
                    expected,
                    "{} {locale}",
                    info.error_key
                );
            }
            assert_eq!(info.message("de-DE"), info.message("en-US"));
        }
        for undefined in [0, 8999, 9000, 9099, 9100] {
            assert!(LocalErrorInfo::for_code(undefined).is_none());
        }
    }

    /// The structured metadata distinguishes local transport failures from legacy numeric aliases.
    #[test]
    fn classifies_legacy_errors_using_their_typed_cause() {
        for (error, code) in [
            (SdkError::NetworkError("unreachable".into()), 9001),
            (SdkError::Timeout, 9002),
            (SdkError::OperationCancelled, 9003),
            (SdkError::NotInitialized, 9010),
            (SdkError::StorageError("unavailable".into()), 9020),
            (SdkError::AlreadyInitialized, 9021),
        ] {
            assert_eq!(error.local_error().unwrap().code, code);
        }
        assert!(SdkError::Parse("invalid document".into())
            .local_error()
            .is_none());
    }
}
