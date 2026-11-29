//! Updates event bus backends.

pub mod basu;

pub use basu::{BasuEventBus, InMemoryBasuEventBus};
