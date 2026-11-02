//! Mock kernel configuration (subset of `MpConfig`, `mp-sdk-core.md` §5).

use crate::error::FfiError;
use serde::Deserialize;

/// Every bridge module name of bridge_version 1 (`ext-bridge-protocol.md` §2).
pub const KNOWN_MODULES: [&str; 8] = [
    "MPAuth",
    "MPFile",
    "MPMedia",
    "MPStore",
    "MPRequest",
    "MPUpdate",
    "MPIM",
    "MPP2P",
];

/// Modules registered when `modules` is omitted.
pub const DEFAULT_MODULES: [&str; 2] = ["MPAuth", "MPUpdate"];

#[derive(Debug, Deserialize)]
struct RawConfig {
    base_url: Option<String>,
    host_key: Option<String>,
    locale: Option<String>,
    platform: Option<String>,
    modules: Option<Vec<String>>,
}

/// Validated mock configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockConfig {
    /// Distribution base URL (`https://…`), used to build the manifest URL.
    pub base_url: String,
    /// Host key `hk_…` (only checked for presence; never logged).
    pub host_key: String,
    /// Accept-Language for the manifest URL (default `zh-CN`).
    pub locale: String,
    /// Platform reported by `__hello` (default `harmony`).
    pub platform: String,
    /// Compiled modules; `MPAuth` is always present.
    pub modules: Vec<String>,
}

impl MockConfig {
    /// Parses and validates `config_json`.
    ///
    /// Output: the config, or 1001 with `details.fields` naming every missing / invalid field
    /// (`base_url`, `host_key`, `modules`) or `details.reason = invalid_json`.
    pub fn parse(config_json: &str) -> Result<Self, FfiError> {
        let raw: RawConfig = serde_json::from_str(config_json)
            .map_err(|_| FfiError::invalid_with_reason("invalid_json"))?;
        let mut bad: Vec<&str> = Vec::new();
        let base_url = raw.base_url.unwrap_or_default();
        if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
            bad.push("base_url");
        }
        let host_key = raw.host_key.unwrap_or_default();
        if host_key.trim().is_empty() {
            bad.push("host_key");
        }
        let mut modules: Vec<String> = match raw.modules {
            Some(list) => list,
            None => DEFAULT_MODULES.iter().map(|m| m.to_string()).collect(),
        };
        if modules.iter().any(|m| !KNOWN_MODULES.contains(&m.as_str())) {
            bad.push("modules");
        }
        if !bad.is_empty() {
            return Err(FfiError::invalid_params(&bad));
        }
        if !modules.iter().any(|m| m == "MPAuth") {
            modules.insert(0, "MPAuth".into());
        }
        modules.dedup();
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            host_key,
            locale: raw.locale.unwrap_or_else(|| "zh-CN".into()),
            platform: raw.platform.unwrap_or_else(|| "harmony".into()),
            modules,
        })
    }

    /// Whether `module` is compiled into this instance.
    pub fn has_module(&self, module: &str) -> bool {
        self.modules.iter().any(|m| m == module)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minimal_config_gets_defaults() {
        let c = MockConfig::parse(r#"{"base_url":"https://d.example/","host_key":"hk_1"}"#)
            .expect("valid");
        assert_eq!(c.base_url, "https://d.example");
        assert_eq!(c.modules, vec!["MPAuth", "MPUpdate"]);
        assert_eq!(c.platform, "harmony");
    }

    #[test]
    fn missing_fields_are_listed() {
        let e = MockConfig::parse(r#"{"modules":["MPNope"]}"#).expect_err("invalid");
        assert_eq!(e.code, 1001);
        let fields = e.details.expect("details")["fields"].clone();
        assert_eq!(
            fields,
            serde_json::json!(["base_url", "host_key", "modules"])
        );
    }

    #[test]
    fn invalid_json_reason() {
        let e = MockConfig::parse("{").expect_err("invalid");
        assert_eq!(e.details.expect("details")["reason"], "invalid_json");
    }

    #[test]
    fn mpauth_always_present() {
        let c =
            MockConfig::parse(r#"{"base_url":"https://x","host_key":"hk","modules":["MPFile"]}"#)
                .expect("valid");
        assert!(c.has_module("MPAuth") && c.has_module("MPFile") && !c.has_module("MPUpdate"));
    }
}
