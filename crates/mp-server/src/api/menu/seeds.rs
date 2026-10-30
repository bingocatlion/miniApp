//! Admin feature menu seeds (data-driven).
//!
//! The seed list used by `POST /api/v1/menu/sync-admin-features` lives in
//! `admin_feature_menu_seeds.json` next to this file. It is embedded at compile time and parsed
//! once (forced when the menu routes are configured at startup).

use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Embedded seed data (`admin_feature_menu_seeds.json`).
const ADMIN_FEATURE_MENU_SEEDS_JSON: &str = include_str!("admin_feature_menu_seeds.json");

/// One admin feature menu seed (a router row created/updated by the admin feature menu sync).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct AdminFeatureMenuSeed {
    /// Router name.
    pub(super) name: String,
    /// Absolute route path.
    pub(super) path: String,
    /// Menu title.
    pub(super) title: String,
    /// Absolute path of the parent menu (`None` for root menus).
    pub(super) parent_path: Option<String>,
    /// Menu icon.
    pub(super) icon: Option<String>,
    /// Frontend component (`None` = layout shell).
    pub(super) component: Option<String>,
    /// Redirect target.
    pub(super) redirect: Option<String>,
    /// Permission code bound to the menu.
    pub(super) permission_code: Option<String>,
    /// Whether the menu is hidden from navigation.
    pub(super) hide_menu: bool,
    /// Sort order within the parent.
    pub(super) order_no: i32,
    /// Router status (1 = enabled).
    pub(super) status: i32,
}

/// Seeds parsed from the embedded data file, initialised on first access.
static ADMIN_FEATURE_MENU_SEEDS: LazyLock<Vec<AdminFeatureMenuSeed>> = LazyLock::new(|| {
    let seeds = load_admin_feature_menu_seeds()
        .expect("embedded admin_feature_menu_seeds.json must parse (covered by unit tests)");
    tracing::debug!(count = seeds.len(), "admin feature menu seeds loaded");
    seeds
});

/// Parses a JSON array of admin feature menu seeds.
pub(super) fn parse_admin_feature_menu_seeds(
    json: &str,
) -> Result<Vec<AdminFeatureMenuSeed>, serde_json::Error> {
    serde_json::from_str(json)
}

/// Parses the embedded `admin_feature_menu_seeds.json`.
pub(super) fn load_admin_feature_menu_seeds() -> Result<Vec<AdminFeatureMenuSeed>, serde_json::Error>
{
    parse_admin_feature_menu_seeds(ADMIN_FEATURE_MENU_SEEDS_JSON)
}

/// Forces parsing of the embedded seeds (called once at startup when routes are configured).
pub(super) fn preload_admin_feature_menu_seeds() {
    LazyLock::force(&ADMIN_FEATURE_MENU_SEEDS);
}

/// Returns the admin feature menu seeds in data-file order.
pub(super) fn admin_feature_menu_seeds() -> Vec<AdminFeatureMenuSeed> {
    ADMIN_FEATURE_MENU_SEEDS.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SHA-256 of the compact JSON serialization of the legacy hand-written builder output
    /// (122 seeds), captured when the seeds moved to the data file.
    const LEGACY_SEEDS_SHA256: &str =
        "7258bf66c19c2ad8de73ac2b4845255fc6bfa743b579b0cf6277b382c807c7cf";

    /// Golden fingerprint: the loaded seeds serialize to exactly the legacy builder's output.
    #[test]
    fn admin_feature_menu_seeds_match_legacy_fingerprint() {
        use sha2::{Digest, Sha256};
        let seeds = admin_feature_menu_seeds();
        assert_eq!(seeds.len(), 122);
        let compact = serde_json::to_string(&seeds).expect("seeds serialize");
        let digest = hex::encode(Sha256::digest(compact.as_bytes()));
        assert_eq!(digest, LEGACY_SEEDS_SHA256);
    }

    /// Unknown fields and malformed data are rejected instead of silently producing seeds.
    #[test]
    fn parse_admin_feature_menu_seeds_rejects_unknown_fields() {
        let json = r#"[{"name":"A","path":"/a","title":"A","parent_path":null,"icon":null,
            "component":null,"redirect":null,"permission_code":null,"hide_menu":false,
            "order_no":0,"status":1,"extra":true}]"#;
        assert!(parse_admin_feature_menu_seeds(json).is_err());
        assert!(parse_admin_feature_menu_seeds("{}").is_err());
        assert_eq!(parse_admin_feature_menu_seeds("[]").unwrap(), Vec::new());
    }
}
