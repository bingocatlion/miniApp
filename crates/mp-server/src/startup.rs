//! Startup dependency policies for required services and degradable adapters.

use std::io;

/// Returns a required dependency or a sanitized startup error.
pub fn required_dependency<T, E>(name: &'static str, result: Result<T, E>) -> io::Result<T> {
    match result {
        Ok(dependency) => Ok(dependency),
        Err(_) => {
            log::error!("required startup dependency failed: {name}");
            Err(io::Error::other(format!("{name} initialization failed")))
        }
    }
}

/// Returns an optional dependency, logging a sanitized warning when it is unavailable.
pub fn optional_dependency<T>(name: &'static str, result: Option<T>) -> Option<T> {
    if result.is_none() {
        log::warn!("optional startup dependency unavailable; degraded mode selected: {name}");
    }
    result
}
