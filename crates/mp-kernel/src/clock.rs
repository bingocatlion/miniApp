//! Injectable time for runtime services.

use chrono::{DateTime, Utc};

/// Injectable UTC time for service decisions and background maintenance.
pub trait Clock: Send + Sync {
    /// Returns the current instant.
    fn now(&self) -> DateTime<Utc>;
}

/// Uses the host's system clock.
pub struct SystemClock;

impl Clock for SystemClock {
    /// Reads the current UTC time.
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}
