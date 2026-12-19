//! Deterministic distribution policies shared by the manifest and launch services.

pub mod bucketing;

pub use semver::Version as DiminaVersion;
use serde::{Deserialize, Serialize};

/// Distribution metadata for one active release slot.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReleaseSlot {
    pub version_code: i64,
    pub version_name: String,
    /// Entry from the selected artifact, empty only for incomplete legacy metadata.
    /// A snapshot without this field predates iOS manifest support and must be reloaded.
    pub entry_path: String,
    pub storage_key: String,
    pub sha256: String,
    pub size: i64,
    pub ratio: i32,
    pub min_dimina: Option<DiminaVersion>,
}
