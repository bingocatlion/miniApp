//! Mini-program distribution updates (feature `updates`, f6 design D2).
//!
//! Not to be confused with the IM incremental update stream, which lives in
//! [`crate::im::sync`] (feature `im`). This module owns the SDK side of the distribution
//! plane (`docs/detailed-design/sdk/mp-sdk-core.md` §2 `updates/`):
//!
//! - [`events`]: `dist.events.batch` event records and batching limits.
//! - [`manifest`]: manifest URL assembly (`…/manifest?mt=<mpmt_>&lang=`, R26) and the
//!   `mpmt_` rotation window.
//! - [`launch`]: the `LaunchPlan` returned by `prepare_launch` and the offline cache rule of
//!   `dist.launch.check` (R27).
//!
//! f6 group 2 delivers the types and the pure rules; the HTTP calls are wired by f6 group 4
//! (`prepare_launch` signature, task 4.10), f6 group 6 (event queue) and f7 tasks 5.1–5.6.

pub mod events;
pub mod launch;
pub mod manifest;

pub use events::{split_event_batches, TrackEvent, EVENT_BATCH_MAX};
pub use launch::{LaunchCacheEntry, LaunchDecision, LaunchPlan};
pub use manifest::{manifest_url, ManifestToken};
