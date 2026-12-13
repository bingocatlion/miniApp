//! Server-side IM runtime components shared by platform hosts.

#[cfg(feature = "server")]
pub mod cluster;
#[cfg(feature = "server")]
pub mod device_ready;
#[cfg(feature = "postgres")]
pub mod envelope;
#[cfg(feature = "postgres")]
pub mod groups;
#[cfg(feature = "server")]
pub mod p2p;
#[cfg(feature = "server")]
pub mod protocol;
#[cfg(feature = "server")]
pub mod push;
#[cfg(feature = "server")]
pub mod routing;
#[cfg(feature = "server")]
mod runtime;
#[cfg(feature = "server")]
pub use runtime::{start, stop, BackgroundWorkers, PeriodicTask, ProtocolLifecycle, Runtime};
#[cfg(feature = "postgres")]
pub mod tenancy;
#[cfg(feature = "server")]
pub mod updates;
