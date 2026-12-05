// Feature filtering for the platform and IM UDL sources (f6 design D7).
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
pub const FILTERED_FEATURES: [&str; 7] = [
    "im",
    "im-group",
    "host",
    "p2p",
    "animation",
    "e2ee",
    "legacy-client",
];

const PLATFORM_UDL: &str = include_str!("api.udl");
const IM_UDL: &str = include_str!("api_im.udl");

/// Composes the shared interface and the IM fragment into one UniFFI namespace.
pub fn filter_api_udl(enabled: &BTreeSet<&str>) -> Result<String, String> {
    let mut platform = filter_named_udl(PLATFORM_UDL, "api.udl", enabled)?;
    let im = filter_named_udl(IM_UDL, "api_im.udl", enabled)?;
    if enabled.contains("im") {
        platform.push_str(&im);
    }
    Ok(platform)
}

/// Converts the UDL feature name to Cargo's build-script environment key.
pub fn cargo_feature_key(name: &str) -> String {
    format!(
        "CARGO_FEATURE_{}",
        name.to_ascii_uppercase().replace('-', "_")
    )
}

/// Returns the feature name when `trimmed` is `// @feature(<name>) <kind>`.
fn parse_marker<'a>(trimmed: &'a str, kind: &str) -> Option<&'a str> {
    let rest = trimmed.strip_prefix("// @feature(")?;
    let (name, tail) = rest.split_once(')')?;
    (tail.trim() == kind
        && !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)))
    .then_some(name)
}

/// Returns `udl` with every `@feature(<name>)` section kept when `<name>` (and every enclosing
/// section's feature) is in `enabled`, otherwise removed; marker lines are always dropped.
///
/// # Errors
/// Returns a description when markers are malformed, unbalanced, mismatched, unterminated or a
/// feature is nested inside itself.
pub fn filter_udl(udl: &str, enabled: &BTreeSet<&str>) -> Result<String, String> {
    filter_named_udl(udl, "api.udl", enabled)
}

/// Attributes invalid feature boundaries to the fragment where they appear.
fn filter_named_udl(udl: &str, file: &str, enabled: &BTreeSet<&str>) -> Result<String, String> {
    let mut out = String::with_capacity(udl.len());
    // Open sections: (feature, 0-based line of the begin marker).
    let mut open: Vec<(&str, usize)> = Vec::new();
    for (index, line) in udl.lines().enumerate() {
        let trimmed = line.trim();
        if let Some(name) = parse_marker(trimmed, "begin") {
            if let Some((_, at)) = open.iter().find(|(n, _)| *n == name) {
                return Err(format!(
                    "{file}:{}: nested {name} section (opened at line {})",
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
                        "{file}:{}: {name} end marker closes {top} section opened at line {}",
                        index + 1,
                        at + 1
                    ))
                }
                None => {
                    return Err(format!(
                        "{file}:{}: {name} end marker without begin",
                        index + 1
                    ))
                }
            }
        }
        if trimmed.strip_prefix("// @feature").is_some_and(|suffix| {
            suffix.is_empty() || suffix.starts_with('(') || suffix.starts_with(char::is_whitespace)
        }) {
            return Err(format!("{file}:{}: invalid feature marker", index + 1));
        }
        if open.iter().all(|(name, _)| enabled.contains(name)) {
            out.push_str(line);
            out.push('\n');
        }
    }
    if let Some((name, at)) = open.pop() {
        return Err(format!("{file}:{}: unterminated {name} section", at + 1));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host source only retains the references needed to bind a launch to IM.
    #[test]
    fn real_udl_keeps_im_declarations_in_their_own_source() {
        for declaration in [
            "interface ImClient {",
            "interface MessagingClient {",
            "interface SdkClient {",
            "dictionary ImMessageEvent {",
            "dictionary ImHistoryPage {",
        ] {
            assert!(
                !PLATFORM_UDL.contains(declaration),
                "IM declaration in host source: {declaration}"
            );
            assert!(
                IM_UDL.contains(declaration),
                "missing IM declaration: {declaration}"
            );
        }
    }

    /// Developer grants are available to bound platform hosts without enabling IM.
    #[test]
    fn real_udl_exposes_bound_developer_auth_only_in_host_bindings() {
        let platform = filter_api_udl(&set(&["host"])).unwrap();
        let compat = filter_api_udl(&set(&["im", "legacy-client"])).unwrap();
        for entry in [
            "AuthClient auth()",
            "interface AuthClient",
            "AuthorizeResult authorize(sequence<string> scopes, AuthPrompt prompt)",
            "AuthorizeResult login()",
            "interface AuthorizeResult",
            "UserInfo get_user_info(sequence<string> with_scopes)",
            "interface UserInfo",
            "sequence<Authorization> get_authorizations()",
            "void revoke_authorization(string id)",
            "dictionary Authorization {",
        ] {
            assert!(platform.contains(entry), "host UDL lacks {entry}");
            assert!(!compat.contains(entry), "compatibility UDL exposes {entry}");
        }
        assert!(!platform.contains("dictionary AuthorizeResult"));
    }

    /// The platform message stream belongs to the app, across replacement IM transports.
    #[test]
    fn real_udl_exposes_message_subscription_on_host_app_session() {
        let native_im = filter_api_udl(&set(&["host", "im"])).unwrap();
        let (_, app_session) = native_im.split_once("interface AppSession {").unwrap();
        let (methods, _) = app_session.split_once("\n};").unwrap();
        assert!(
            methods.contains("Subscription subscribe_im_messages(ImMessageListener listener)"),
            "bound native AppSession lacks a message subscription"
        );
        for features in [set(&["host"]), set(&["im"])] {
            assert!(!filter_api_udl(&features)
                .unwrap()
                .contains("ImMessageListener"));
        }
    }

    /// History levels and cursors are exported on the bound native IM client.
    #[test]
    fn real_udl_exposes_history_only_in_the_native_host_im_build() {
        let with_host_im = filter_api_udl(&set(&["host", "im"])).unwrap();
        let (_, im_section) = with_host_im.split_once("interface ImClient {").unwrap();
        let (methods, _) = im_section.split_once("\n};").unwrap();
        assert!(
            methods.contains("ImHistoryPage history("),
            "bound native ImClient lacks history"
        );
        for features in [set(&["host"]), set(&["im"]), set(&[])] {
            assert!(!filter_api_udl(&features).unwrap().contains("ImHistoryPage"));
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

    /// A malformed gate must fail generation before its declarations can escape filtering.
    #[test]
    fn rejects_malformed_feature_markers() {
        for marker in [
            "// @feature(im-group begin",
            "// @feature(e2ee) start",
            "// @feature() begin",
            "// @feature(im group) begin",
            "// @feature (p2p) begin",
        ] {
            let source = format!("namespace sdk {{}};\n{marker}\ninterface OptionalApi {{}};\n");
            let error =
                filter_udl(&source, &set(&[])).expect_err("a malformed gate must fail closed");
            assert_eq!(error, "api.udl:2: invalid feature marker");
        }
        let comment = "// @featured documentation\n";
        assert_eq!(filter_udl(comment, &set(&[])).unwrap(), comment);
    }

    /// The feature names accepted by the parser map to the keys emitted by Cargo.
    #[test]
    fn maps_optional_features_to_cargo_environment_keys() {
        assert!(FILTERED_FEATURES.contains(&"im-group"));
        assert!(FILTERED_FEATURES.contains(&"e2ee"));
        assert_eq!(cargo_feature_key("im-group"), "CARGO_FEATURE_IM_GROUP");
        assert_eq!(cargo_feature_key("e2ee"), "CARGO_FEATURE_E2EE");
    }

    /// The reserved feature names can gate declarations independently of their parent sections.
    #[test]
    fn filters_group_and_e2ee_markers_independently() {
        let source = "// @feature(im) begin\n// @feature(im-group) begin\nGroup\n// @feature(im-group) end\n// @feature(e2ee) begin\nE2ee\n// @feature(e2ee) end\n// @feature(im) end\n";
        assert_eq!(filter_udl(source, &set(&["im"])).unwrap(), "");
        assert_eq!(
            filter_udl(source, &set(&["im", "im-group"])).unwrap(),
            "Group\n"
        );
        assert_eq!(filter_udl(source, &set(&["im", "e2ee"])).unwrap(), "E2ee\n");
        assert_eq!(filter_udl(source, &set(&["im-group", "e2ee"])).unwrap(), "");
    }

    /// Channel-only commands require the group binding, while private peer messaging remains usable.
    #[test]
    fn real_udl_without_im_group_has_no_im_group_api() {
        let direct = set(&["host", "im"]);
        let group = set(&["host", "im", "im-group"]);
        let direct_udl = filter_api_udl(&direct).unwrap();
        let group_udl = filter_api_udl(&group).unwrap();
        for name in [
            "send_feed_media",
            "send_feed_media_to_peer",
            "forward_messages_from_channel",
            "forward_messages_between_peers",
            "send_message_to_peer",
            "report_channel_spam",
            "report_channel_antispam_false_positive",
            "edit_peer_message",
            "delete_peer_messages",
            "read_peer_history",
            "read_peer_message_contents",
            "received_peer_messages",
            "set_peer_typing",
            "get_peer_message_views",
            "get_peer_message_views_summary",
            "get_peer_replies_count",
            "get_peer_replies_summary",
            "get_peer_discussion_unread_count",
            "get_peer_discussion_summary",
            "get_peer_unread_mentions_count",
            "get_peer_unread_mentions_summary",
            "read_peer_mentions",
            "get_peer_recent_locations_count",
            "get_peer_recent_locations_summary",
            "get_peer_settings_related_count",
            "get_peer_settings_summary",
            "get_peer_dialogs_count",
            "get_peer_dialogs_summary",
            "get_peer_dialog_unread_marks_count",
            "get_peer_dialog_unread_marks_summary",
            "mark_peer_dialog_unread",
            "get_chat_list_summary",
            "delete_chat",
            "update_chat_settings",
            "get_peer_saved_dialogs_count",
            "get_peer_saved_dialogs_by_id_count",
            "get_peer_saved_dialogs_by_id_summary",
            "get_peer_saved_dialogs_summary",
            "toggle_peer_saved_dialog_pin",
            "reorder_pinned_saved_dialogs",
            "read_peer_discussion",
            "join_channel_peer",
            "leave_channel_peer",
            "toggle_channel_join_request",
            "set_channel_slow_mode",
            "toggle_channel_forum",
            "get_feed_compat_usage_stats",
            "reset_feed_compat_usage_stats",
            "add_participant",
            "remove_participant",
        ] {
            let declaration = format!(" {name}(");
            assert!(
                !direct_udl.contains(&declaration),
                "direct UDL exposes {name}"
            );
            assert!(group_udl.contains(&declaration), "group UDL lacks {name}");
        }
        assert!(direct_udl.contains(" string send_message("));
        assert!(direct_udl.contains("interface ImClient {"));
    }

    /// Encrypted operations are reserved, while selection and diagnostics remain available.
    #[test]
    fn real_udl_without_e2ee_has_no_e2ee_api() {
        let regular = set(&["host", "im", "im-group", "p2p", "legacy-client"]);
        let mut reserved = regular.clone();
        reserved.insert("e2ee");
        let regular_udl = filter_api_udl(&regular).unwrap();
        let reserved_udl = filter_api_udl(&reserved).unwrap();
        for name in [
            "e2ee_init_private_runtime",
            "e2ee_attach_private_runtime_to_updates",
            "e2ee_set_chat_peer_mapping",
            "e2ee_set_chat_peer_candidates",
            "e2ee_upload_identity_key",
            "e2ee_check_identity_key",
            "e2ee_upload_signed_prekey",
            "e2ee_upload_one_time_prekeys",
            "e2ee_get_key_bundle",
            "e2ee_get_prekey_count",
            "e2ee_get_devices",
            "upload_encrypted_file",
            "e2ee_encrypt_private_with_auto_session",
            "e2ee_decrypt_private",
        ] {
            let declaration = format!(" {name}(");
            assert!(
                !regular_udl.contains(&declaration),
                "regular UDL exposes {name}"
            );
            assert!(
                reserved_udl.contains(&declaration),
                "reserved UDL lacks {name}"
            );
        }
        assert!(!regular_udl.contains("enum E2eePrivateStoreBackendType"));
        assert!(reserved_udl.contains("enum E2eePrivateStoreBackendType"));
        assert!(regular_udl.contains("Name=from_platform_with_encryption"));
        assert!(regular_udl.contains("E2eeMetricsSnapshot get_e2ee_metrics_snapshot()"));
        assert!(regular_udl.contains("e2ee_runtime_capabilities()"));
    }

    /// No feature combination may expose a management identifier in the production interface.
    #[test]
    fn real_udl_has_no_management_api_in_all_feature_combinations() {
        let combinations = 1 << FILTERED_FEATURES.len();
        for mask in 0..combinations {
            let enabled = FILTERED_FEATURES
                .into_iter()
                .enumerate()
                .filter_map(|(index, name)| (mask & (1 << index) != 0).then_some(name))
                .collect();
            let output = filter_api_udl(&enabled).unwrap();
            let has_management_identifier = output
                .lines()
                .map(|line| line.split("//").next().unwrap())
                .flat_map(|line| line.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_'))
                .any(|identifier| identifier.to_ascii_lowercase().starts_with("management"));
            assert!(
                !has_management_identifier,
                "management exposed for {enabled:?}"
            );
        }
    }

    #[test]
    fn real_udl_without_p2p_has_no_p2p_api() {
        let filtered = filter_api_udl(&set(&["im", "animation"])).expect("markers");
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
        assert!(filtered.contains("interface MessagingClient"));
        assert!(filtered.contains("interface AnimationManager"));
    }

    #[test]
    fn real_udl_with_p2p_keeps_p2p_api() {
        let filtered =
            filter_api_udl(&set(&["im", "p2p", "host", "animation"])).expect("balanced markers");
        assert!(filtered.contains("interface P2pChatService"));
        assert!(filtered.contains("interface P2pClient"));
        assert!(filtered.contains("P2pClient p2p()"));
        assert!(filtered.contains("interface P2pMailboxBatch"));
        let compatibility = filter_api_udl(&set(&["im", "p2p", "host", "legacy-client"])).unwrap();
        assert!(compatibility.contains("P2pMailboxSyncSummary sync_p2p_mailbox_once"));
        // Marker lines themselves are dropped (the file header only mentions them in prose).
        assert!(filtered
            .lines()
            .all(|line| !line.trim().starts_with("// @feature(")));
    }

    /// Ensures the platform host is present in the requested binding configurations.
    #[test]
    fn real_udl_filters_the_native_host_facade() {
        let only_im = filter_api_udl(&set(&["im"])).unwrap();
        let with_host = filter_api_udl(&set(&["im", "host"])).unwrap();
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
            "resolve_private_push_peer(",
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
        let filtered = filter_api_udl(&set(&["host"])).unwrap();
        for api in [
            "interface SdkClient",
            "create_client(",
            "dictionary SdkConfig",
            "interface SdkUpdateListener",
            "register_push_token(",
            "resolve_private_push_peer(",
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

    /// Local Store is only accessible through a bound platform host.
    #[test]
    fn real_udl_exports_app_store_only_in_host_bindings() {
        let host = filter_api_udl(&set(&["host"])).unwrap();
        let im = filter_api_udl(&set(&["im"])).unwrap();
        for entry in [
            "StoreClient store()",
            "interface StoreClient",
            "bytes? get(string key)",
            "void set(string key, bytes value, u64? ttl_secs)",
            "void delete(string key)",
            "KvPage query(string prefix, u32 limit, string? cursor)",
            "u64 clear()",
        ] {
            assert!(host.contains(entry), "host UDL lacks {entry}");
            assert!(!im.contains(entry), "IM-only UDL exposes {entry}");
        }
    }

    /// A platform host must bind IM through its application session.
    #[test]
    fn real_udl_with_host_im_excludes_the_integrated_client() {
        let platform = filter_api_udl(&set(&["host", "im", "p2p", "animation"])).unwrap();
        for entry in [
            "interface SdkClient",
            "dictionary SdkConfig",
            "create_client(",
        ] {
            assert!(!platform.contains(entry), "platform UDL exposes {entry}");
        }
        for entry in [
            "interface AppSession",
            "ImClient im()",
            "interface PlatformMediaProcessor",
        ] {
            assert!(platform.contains(entry), "platform UDL lacks {entry}");
        }
    }

    /// Keeps HTTP-auth constructors out of ordinary native messaging bindings.
    #[test]
    fn real_udl_separates_wire2_and_legacy_messaging_construction() {
        let native = filter_api_udl(&set(&["host", "im", "im-group", "animation"])).unwrap();
        let compatibility =
            filter_api_udl(&set(&["host", "im", "im-group", "legacy-client"])).unwrap();
        let native_im = native.split_once("interface MessagingClient {").unwrap().1;
        let native_im = native_im.split_once("\n};").unwrap().0;
        assert!(!native_im.contains("AuthManager auth_manager"));
        assert!(native_im.contains("Name=for_wire2"));
        assert!(native_im.contains("void join_channel_peer("));
        assert!(native.contains("ImClient im()"));
        assert!(compatibility.contains("interface MessagingClient {"));
        assert!(compatibility.contains("[Name=newWithStorageConfig, Async, Throws=SdkError]"));
        assert!(
            compatibility.contains("constructor(string api_endpoint, AuthManager auth_manager);")
        );
    }

    /// Separates the platform's authorized files and local media from legacy HTTP credentials.
    #[test]
    fn real_udl_separates_platform_files_from_legacy_authentication() {
        let native = filter_api_udl(&set(&["host", "im", "im-group", "animation"])).unwrap();
        for entry in [
            "interface AuthManager",
            "interface AuthEventListener",
            "interface FileClient",
        ] {
            assert!(!native.contains(entry), "platform UDL exposes {entry}");
        }
        for entry in [
            "Name=open_local",
            "OpenFileMetadata file_metadata(",
            "string upload_file(",
            "interface PlatformMediaProcessor",
        ] {
            assert!(native.contains(entry), "platform UDL lacks {entry}");
        }
        let compatibility = filter_api_udl(&set(&["host", "im", "legacy-client"])).unwrap();
        for entry in [
            "interface AuthManager",
            "constructor(string api_endpoint, AuthManager auth_manager);",
            "constructor(FileClient file_client);",
        ] {
            assert!(
                compatibility.contains(entry),
                "compatibility UDL lacks {entry}"
            );
        }
    }

    /// Callers of the previous SDK can generate their compatibility artifact explicitly.
    #[test]
    fn real_udl_with_legacy_client_preserves_the_compatibility_api() {
        let compatibility = filter_api_udl(&set(&["im", "legacy-client"])).unwrap();
        for entry in [
            "interface SdkClient",
            "dictionary SdkConfig",
            "create_client(",
        ] {
            assert!(
                compatibility.contains(entry),
                "compatibility UDL lacks {entry}"
            );
        }
        let without_im = filter_api_udl(&set(&["legacy-client"])).unwrap();
        assert!(!without_im.contains("create_client("));
    }

    /// Disabling IM removes messaging declarations while retaining other enabled modules.
    #[test]
    fn real_udl_without_im_has_no_im_api() {
        let filtered = filter_api_udl(&set(&["host", "animation"])).expect("markers");
        for name in [
            "interface ImClient",
            "interface MessagingClient",
            "interface MessageListener",
            "interface ConnectionStateListener",
            "dictionary Message ",
            "dictionary SdkDialogPage",
            "enum ConnectionState",
        ] {
            assert!(!filtered.contains(name), "non-im UDL still exposes {name}");
        }
        assert!(!filtered.contains("interface AuthManager"));
        assert!(filtered.contains("interface FileManager"));
        assert!(filtered.contains("interface AnimationManager"));
    }

    /// Turning off animation leaves the shared media processor and IM declarations available.
    #[test]
    fn real_udl_without_animation_has_no_animation_api() {
        let filtered = filter_api_udl(&set(&["host", "im"])).expect("markers");
        assert!(!filtered.contains("interface AnimationManager"));
        assert!(!filtered.contains("AnimationState"));
        assert!(filtered.contains("interface PlatformMediaProcessor"));
        assert!(filtered.contains("interface ImClient"));
    }
}
