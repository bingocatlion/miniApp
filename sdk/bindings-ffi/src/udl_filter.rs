// Feature filtering for `api.udl`.
//
// UniFFI UDL has no `cfg`, so optional API sections are wrapped in marker lines:
//
// ```text
// // @feature(p2p) begin
// interface P2pChatService { ... };
// // @feature(p2p) end
// ```
//
// `build.rs` (via `include!`) writes the filtered UDL to `OUT_DIR/api.udl` and generates the
// scaffolding from it. SDK P2P is kept but disabled by default (user decision 2026-10-27).
// Without the `p2p` cargo feature, no P2P interface reaches the generated bindings.
// This file is shared by `build.rs` and the crate's unit tests, so it must stay std-only.

/// Marker opening a P2P-only UDL section (must be the whole trimmed line).
pub const P2P_BEGIN_MARKER: &str = "// @feature(p2p) begin";
/// Marker closing a P2P-only UDL section (must be the whole trimmed line).
pub const P2P_END_MARKER: &str = "// @feature(p2p) end";

/// Returns `udl` with P2P sections kept (`p2p_enabled`) or removed, and the marker lines dropped.
///
/// # Errors
/// Returns a description when markers are nested, unbalanced or unterminated.
pub fn filter_udl(udl: &str, p2p_enabled: bool) -> Result<String, String> {
    let mut out = String::with_capacity(udl.len());
    let mut inside: Option<usize> = None;
    for (index, line) in udl.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed == P2P_BEGIN_MARKER {
            if let Some(open) = inside {
                return Err(format!(
                    "api.udl:{}: nested p2p section (opened at line {})",
                    index + 1,
                    open + 1
                ));
            }
            inside = Some(index);
            continue;
        }
        if trimmed == P2P_END_MARKER {
            if inside.take().is_none() {
                return Err(format!(
                    "api.udl:{}: p2p end marker without begin",
                    index + 1
                ));
            }
            continue;
        }
        if inside.is_none() || p2p_enabled {
            out.push_str(line);
            out.push('\n');
        }
    }
    if let Some(open) = inside {
        return Err(format!("api.udl:{}: unterminated p2p section", open + 1));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "a\n// @feature(p2p) begin\nP2pX\n// @feature(p2p) end\nb\n";

    #[test]
    fn removes_p2p_sections_when_disabled() {
        assert_eq!(filter_udl(SAMPLE, false).unwrap(), "a\nb\n");
    }

    #[test]
    fn keeps_p2p_sections_without_markers_when_enabled() {
        assert_eq!(filter_udl(SAMPLE, true).unwrap(), "a\nP2pX\nb\n");
    }

    #[test]
    fn rejects_unbalanced_markers() {
        assert!(filter_udl("// @feature(p2p) begin\nx\n", false).is_err());
        assert!(filter_udl("x\n// @feature(p2p) end\n", false).is_err());
        assert!(filter_udl(
            "// @feature(p2p) begin\n// @feature(p2p) begin\n// @feature(p2p) end\n",
            false
        )
        .is_err());
    }

    #[test]
    fn real_udl_without_p2p_has_no_p2p_api() {
        let filtered = filter_udl(include_str!("api.udl"), false).expect("balanced markers");
        for name in [
            "P2pChatService",
            "P2pDiscoveryService",
            "P2pServerState",
            "P2pMailboxSyncSummary",
            "P2pDeliveryAck",
            "P2pTransportCapability",
            "sync_p2p_mailbox_once",
        ] {
            assert!(!filtered.contains(name), "default UDL still exposes {name}");
        }
        // Non-P2P API is untouched.
        assert!(filtered.contains("void trigger_updates_sync_once()"));
        assert!(filtered.contains("interface SdkClient"));
    }

    #[test]
    fn real_udl_with_p2p_keeps_p2p_api() {
        let filtered = filter_udl(include_str!("api.udl"), true).expect("balanced markers");
        assert!(filtered.contains("interface P2pChatService"));
        assert!(filtered.contains("P2pMailboxSyncSummary sync_p2p_mailbox_once"));
        // Marker lines themselves are dropped (the file header only mentions them in prose).
        assert!(filtered
            .lines()
            .all(|line| line.trim() != P2P_BEGIN_MARKER && line.trim() != P2P_END_MARKER));
    }
}
