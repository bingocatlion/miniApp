// Feature filtering for `api.udl` (f6 design D7).
//
// UniFFI UDL has no `cfg`, so optional API sections are wrapped in marker lines naming a cargo
// feature of this crate:
//
// ```text
// // @feature(p2p) begin
// interface P2pChatService { ... };
// // @feature(p2p) end
// ```
//
// `build.rs` (via `include!`) collects the enabled features from `CARGO_FEATURE_*`, writes the
// filtered UDL to `OUT_DIR/api.udl` and generates the scaffolding from it, so an API section
// reaches the generated bindings only when its feature is on (`im` for messaging, `p2p` for
// SDK P2P, `animation` for the animation player). Sections may nest (a `p2p` section inside an
// `im` section is kept only when both are enabled); a feature cannot be nested inside itself.
// This file is shared by `build.rs` and the crate's unit tests, so it must stay std-only.

use std::collections::BTreeSet;

/// Features whose sections `build.rs` filters (each maps to `CARGO_FEATURE_<NAME>`).
pub const FILTERED_FEATURES: [&str; 4] = ["im", "host", "p2p", "animation"];

/// Returns the feature name when `trimmed` is `// @feature(<name>) <kind>`.
fn parse_marker<'a>(trimmed: &'a str, kind: &str) -> Option<&'a str> {
    let rest = trimmed.strip_prefix("// @feature(")?;
    let (name, tail) = rest.split_once(')')?;
    (tail.trim() == kind && !name.is_empty()).then_some(name)
}

/// Returns `udl` with every `@feature(<name>)` section kept when `<name>` (and every enclosing
/// section's feature) is in `enabled`, otherwise removed; marker lines are always dropped.
///
/// # Errors
/// Returns a description when markers are unbalanced, mismatched, unterminated or a feature
/// is nested inside itself.
pub fn filter_udl(udl: &str, enabled: &BTreeSet<&str>) -> Result<String, String> {
    let mut out = String::with_capacity(udl.len());
    // Open sections: (feature, 0-based line of the begin marker).
    let mut open: Vec<(&str, usize)> = Vec::new();
    for (index, line) in udl.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(name) = parse_marker(trimmed, "begin") {
            if let Some((_, at)) = open.iter().find(|(n, _)| *n == name) {
                return Err(format!(
                    "api.udl:{}: nested {name} section (opened at line {})",
                    index + 1,
                    at + 1
                ));
            }
            open.push((name, index));
            continue;
        }
        if let Some(name) = parse_marker(trimmed, "end") {
            match open.pop() {
                Some((top, _)) if top == name => continue,
                Some((top, at)) => {
                    return Err(format!(
                        "api.udl:{}: {name} end marker closes {top} section opened at line {}",
                        index + 1,
                        at + 1
                    ))
                }
                None => {
                    return Err(format!(
                        "api.udl:{}: {name} end marker without begin",
                        index + 1
                    ))
                }
            }
        }
        if open.iter().all(|(name, _)| enabled.contains(name)) {
            out.push_str(line);
            out.push('\n');
        }
    }
    if let Some((name, at)) = open.pop() {
        return Err(format!("api.udl:{}: unterminated {name} section", at + 1));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The platform message stream belongs to the app, across replacement IM transports.
    #[test]
    fn real_udl_exposes_message_subscription_on_host_app_session() {
        let source = include_str!("api.udl");
        let native_im = filter_udl(source, &set(&["host", "im"])).unwrap();
        let (_, app_session) = native_im.split_once("interface AppSession {").unwrap();
        let (methods, _) = app_session.split_once("\n};").unwrap();
        assert!(
            methods.contains("Subscription subscribe_im_messages(ImMessageListener listener)"),
            "bound native AppSession lacks a message subscription"
        );
        for features in [set(&["host"]), set(&["im"])] {
            assert!(!filter_udl(source, &features)
                .unwrap()
                .contains("ImMessageListener"));
        }
    }

    /// History levels and cursors are exported on the bound native IM client.
    #[test]
    fn real_udl_exposes_history_only_in_the_native_host_im_build() {
        let source = include_str!("api.udl");
        let with_host_im = filter_udl(source, &set(&["host", "im"])).unwrap();
        let (_, im_section) = with_host_im.split_once("interface ImClient {").unwrap();
        let (methods, _) = im_section.split_once("\n};").unwrap();
        assert!(
            methods.contains("ImHistoryPage history("),
            "bound native ImClient lacks history"
        );
        for features in [set(&["host"]), set(&["im"]), set(&[])] {
            assert!(!filter_udl(source, &features)
                .unwrap()
                .contains("ImHistoryPage"));
        }
    }

    const SAMPLE: &str = "a\n// @feature(p2p) begin\nP2pX\n// @feature(p2p) end\nb\n";

    fn set<'a>(names: &[&'a str]) -> BTreeSet<&'a str> {
        names.iter().copied().collect()
    }

    #[test]
    fn removes_p2p_sections_when_disabled() {
        assert_eq!(filter_udl(SAMPLE, &set(&[])).unwrap(), "a\nb\n");
    }

    #[test]
    fn keeps_p2p_sections_without_markers_when_enabled() {
        assert_eq!(filter_udl(SAMPLE, &set(&["p2p"])).unwrap(), "a\nP2pX\nb\n");
    }

    #[test]
    fn keeps_nested_section_only_when_all_enclosing_features_enabled() {
        let udl = "// @feature(im) begin\nI\n// @feature(p2p) begin\nP\n// @feature(p2p) end\n// @feature(im) end\n";
        assert_eq!(filter_udl(udl, &set(&["p2p"])).unwrap(), "");
        assert_eq!(filter_udl(udl, &set(&["im"])).unwrap(), "I\n");
        assert_eq!(filter_udl(udl, &set(&["im", "p2p"])).unwrap(), "I\nP\n");
    }

    #[test]
    fn rejects_unbalanced_markers() {
        let none = set(&[]);
        assert!(filter_udl("// @feature(p2p) begin\nx\n", &none).is_err());
        assert!(filter_udl("x\n// @feature(p2p) end\n", &none).is_err());
        assert!(filter_udl(
            "// @feature(p2p) begin\n// @feature(p2p) begin\n// @feature(p2p) end\n",
            &none
        )
        .is_err());
        assert!(filter_udl(
            "// @feature(im) begin\n// @feature(p2p) begin\n// @feature(im) end\n",
            &none
        )
        .is_err());
    }

    #[test]
    fn real_udl_without_p2p_has_no_p2p_api() {
        let filtered =
            filter_udl(include_str!("api.udl"), &set(&["im", "animation"])).expect("markers");
        for name in [
            "P2pChatService",
            "P2pDiscoveryService",
            "P2pServerState",
            "P2pMailboxSyncSummary",
            "P2pDeliveryAck",
            "P2pTransportCapability",
            "P2pClient",
            "P2pPeerSubscription",
            "P2pMailboxBatch",
            "sync_p2p_mailbox_once",
        ] {
            assert!(!filtered.contains(name), "default UDL still exposes {name}");
        }
        // Non-P2P API is untouched.
        assert!(filtered.contains("void trigger_updates_sync_once()"));
        assert!(filtered.contains("interface SdkClient"));
        assert!(filtered.contains("interface MessagingClient"));
        assert!(filtered.contains("interface AnimationManager"));
    }

    #[test]
    fn real_udl_with_p2p_keeps_p2p_api() {
        let filtered = filter_udl(
            include_str!("api.udl"),
            &set(&["im", "p2p", "host", "animation"]),
        )
        .expect("balanced markers");
        assert!(filtered.contains("interface P2pChatService"));
        assert!(filtered.contains("interface P2pClient"));
        assert!(filtered.contains("P2pClient p2p()"));
        assert!(filtered.contains("P2pMailboxSyncSummary sync_p2p_mailbox_once"));
        // Marker lines themselves are dropped (the file header only mentions them in prose).
        assert!(filtered
            .lines()
            .all(|line| !line.trim().starts_with("// @feature(")));
    }

    /// Ensures the platform host is present in the requested binding configurations.
    #[test]
    fn real_udl_filters_the_native_host_facade() {
        let only_im = filter_udl(include_str!("api.udl"), &set(&["im"])).unwrap();
        let with_host = filter_udl(include_str!("api.udl"), &set(&["im", "host"])).unwrap();
        for name in [
            "interface MpSdkBuilder",
            "interface MpSdk",
            "interface AppSession",
            "prepare_launch(",
            "interface LaunchCheckError",
            "prepare_launch_with_details(",
            "verify_launch_ticket(",
            "bridge_invoke(",
            "bridge_subscribe(",
            "interface BridgeCallError",
            "bridge_invoke_with_details(",
            "bridge_subscribe_with_details(",
        ] {
            assert!(
                !only_im.contains(name),
                "{name} leaked into the legacy binding"
            );
            assert!(
                with_host.contains(name),
                "{name} missing from the native host"
            );
        }
    }

    /// Checks the native host surface when the integrated IM client is disabled.
    #[test]
    fn real_udl_with_host_without_im_excludes_integrated_client() {
        let filtered = filter_udl(include_str!("api.udl"), &set(&["host"])).unwrap();
        for api in [
            "interface SdkClient",
            "create_client(",
            "dictionary SdkConfig",
            "interface SdkUpdateListener",
            "register_push_token(",
        ] {
            assert!(!filtered.contains(api), "host-only bindings expose {api}");
        }
        for api in [
            "interface MpSdkBuilder",
            "interface AppSession",
            "interface PlatformMediaProcessor",
        ] {
            assert!(filtered.contains(api), "host-only bindings omit {api}");
        }
    }

    #[test]
    fn real_udl_without_im_or_animation_drops_messaging_and_animation() {
        let filtered = filter_udl(include_str!("api.udl"), &set(&[])).expect("markers");
        for name in [
            "interface MessagingClient",
            "interface MessageListener",
            "interface ConnectionStateListener",
            "dictionary Message ",
            "dictionary SdkDialogPage",
            "enum ConnectionState",
            "interface AnimationManager",
        ] {
            assert!(!filtered.contains(name), "non-im UDL still exposes {name}");
        }
        assert!(filtered.contains("interface AuthManager"));
        assert!(filtered.contains("interface FileManager"));
    }
}
