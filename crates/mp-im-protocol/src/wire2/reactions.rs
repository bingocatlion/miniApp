//! Limits and snapshot invariants for canonical PLAIN message reactions.

use std::collections::HashSet;

use crate::protocol::MessageReactionRevision;

/// Returns whether the PLAIN conversation supports this exact emoji selection.
pub fn supports_emoji(emoji: &str) -> bool {
    matches!(emoji, "👍" | "❤️" | "😂" | "😮" | "😢" | "🔥" | "🎉")
}

/// Accepts one complete and later snapshot of valid, unique reaction choices for the original.
pub fn valid_revision(revision: &MessageReactionRevision, original_seq: i64) -> bool {
    let mut seen = HashSet::new();
    revision.as_of_conv_seq > original_seq
        && revision.results.iter().all(|summary| {
            supports_emoji(&summary.emoji)
                && seen.insert(&summary.emoji)
                && summary.count > 0
                && summary.recent_user_ids.len() <= 3
                && summary.recent_user_ids.len() <= summary.count as usize
                && summary.recent_user_ids.iter().all(|id| *id > 0)
        })
}
