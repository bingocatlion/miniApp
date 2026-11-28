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
//! The launch facade uses the platform's host-signed HTTP transport. Event delivery and
//! the bridge use their own entry points.

#![doc = include_str!("../../../../docs/detailed-design/sdk/host-launch.md")]

pub mod events;
pub mod launch;
pub(crate) mod launch_cache;
pub mod manifest;

pub use events::{split_event_batches, TrackEvent, EVENT_BATCH_MAX};
pub use launch::{
    LaunchAllowedDomains, LaunchCacheEntry, LaunchDecision, LaunchOptions, LaunchPlan,
    LaunchPolicy, LaunchRefusalDetails, LaunchRefused,
};
pub use manifest::{manifest_url, ManifestToken};
