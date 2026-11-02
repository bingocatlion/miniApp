//! IM incremental sync (f6 task 2.4, design D2).
//!
//! The upstream `updates/` (pts / qts / channel poller / hole manager), `update_state.rs`
//! and `sync_manager.rs` implement IM incremental update sync. They moved here unchanged so
//! the crate-root name `updates` is free of IM meaning; mini-program manifest / package
//! updates live in `crate::mini_updates` (feature `updates`). The crate root re-exports the
//! three modules under their old paths (`crate::updates`, `crate::update_state`,
//! `crate::sync_manager`) so existing IM callers and the bindings keep compiling.
//! `migrations/` holds the IM local database schema used by `updates::migration`.

pub mod sync_manager;
pub mod update_state;
pub mod updates;
