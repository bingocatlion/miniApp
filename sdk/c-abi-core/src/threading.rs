//! Blocking-pool marker and the thread rule for synchronous Port waits (BD-04).
//!
//! A Port callback (`mp_port_cb`) makes the NAPI layer post to the ArkTS thread and wait on a
//! `std::promise`. That wait is only allowed on the SDK's blocking pool; doing it on any other
//! thread (in particular the ArkTS thread that may be inside the call) deadlocks. Threads of the
//! blocking pool are marked with [`mark_current_thread_as_blocking_pool`]; [`check_blocking_wait`]
//! enforces the rule (debug: assertion, release: log + 9030).

use crate::error::FfiError;
use std::cell::Cell;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};

thread_local! {
    static ON_BLOCKING_POOL: Cell<bool> = const { Cell::new(false) };
}

/// What to do when a synchronous wait is attempted outside the blocking pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadPolicy {
    /// Panic (debug builds) — surfaces the bug in tests immediately.
    Panic,
    /// Log and return 9030 (release builds).
    Report,
}

impl ThreadPolicy {
    /// `Panic` with debug assertions, `Report` otherwise.
    pub fn for_build() -> Self {
        if cfg!(debug_assertions) {
            ThreadPolicy::Panic
        } else {
            ThreadPolicy::Report
        }
    }
}

/// Marks the current thread as a blocking-pool thread.
///
/// The real kernel calls this from the blocking pool's thread-start hook; [`spawn_blocking`] does it
/// for the mock kernel.
pub fn mark_current_thread_as_blocking_pool() {
    ON_BLOCKING_POOL.with(|flag| flag.set(true));
}

/// Whether the current thread belongs to the blocking pool.
pub fn is_blocking_pool_thread() -> bool {
    ON_BLOCKING_POOL.with(Cell::get)
}

/// Enforces the blocking-pool rule before a synchronous wait on `what` (a Port name).
///
/// Input: the policy and the Port name. Output: `Ok(())` on a blocking-pool thread; otherwise
/// panics (`Panic`) or returns 9030 (`Report`).
pub fn check_blocking_wait(policy: ThreadPolicy, what: &str) -> Result<(), FfiError> {
    if is_blocking_pool_thread() {
        return Ok(());
    }
    let thread = std::thread::current();
    tracing::error!(
        target: "mp_sdk_c_abi",
        port = what,
        thread = thread.name().unwrap_or("<unnamed>"),
        "synchronous port wait outside the blocking pool (BD-04)"
    );
    match policy {
        ThreadPolicy::Panic => panic!("BD-04: port `{what}` waited outside the blocking pool"),
        ThreadPolicy::Report => Err(FfiError::thread_violation(what)),
    }
}

static NEXT_THREAD: AtomicU64 = AtomicU64::new(1);

/// Thread-name prefix of blocking-pool threads spawned by [`spawn_blocking`].
pub const BLOCKING_THREAD_PREFIX: &str = "mp-sdk-blocking-";

/// Runs `job` on a new blocking-pool thread (marked, named `mp-sdk-blocking-<n>`).
///
/// This is the mock kernel's executor; the real kernel uses its runtime's blocking pool.
pub fn spawn_blocking<F>(job: F) -> io::Result<()>
where
    F: FnOnce() + Send + 'static,
{
    let n = NEXT_THREAD.fetch_add(1, Ordering::Relaxed);
    std::thread::Builder::new()
        .name(format!("{BLOCKING_THREAD_PREFIX}{n}"))
        .spawn(move || {
            mark_current_thread_as_blocking_pool();
            job();
        })
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn caller_thread_is_not_blocking_pool() {
        assert!(!is_blocking_pool_thread());
        let err = check_blocking_wait(ThreadPolicy::Report, "secure_storage.get")
            .expect_err("must refuse");
        assert_eq!(err.code, 9030);
    }

    #[test]
    #[should_panic(expected = "BD-04")]
    fn panic_policy_asserts() {
        let _ = check_blocking_wait(ThreadPolicy::Panic, "secure_storage.get");
    }

    #[test]
    fn spawned_thread_is_marked_and_named() {
        let (tx, rx) = mpsc::channel();
        spawn_blocking(move || {
            let name = std::thread::current().name().map(str::to_owned);
            tx.send((
                is_blocking_pool_thread(),
                name,
                check_blocking_wait(ThreadPolicy::Panic, "p"),
            ))
            .expect("send");
        })
        .expect("spawn");
        let (marked, name, check) = rx.recv().expect("recv");
        assert!(marked);
        assert!(name.expect("named").starts_with(BLOCKING_THREAD_PREFIX));
        assert!(check.is_ok());
    }

    #[test]
    fn build_policy_matches_debug_assertions() {
        let expected = if cfg!(debug_assertions) {
            ThreadPolicy::Panic
        } else {
            ThreadPolicy::Report
        };
        assert_eq!(ThreadPolicy::for_build(), expected);
    }
}
