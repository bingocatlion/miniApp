//! Shares UniFFI future machinery between exports with the same Rust return type.

use std::future::Future;

use futures::future::BoxFuture;
use uniffi_runtime::{Handle, LiftArgsError, LowerReturn, RustBuffer};

/// Erases the generated future's concrete type before UniFFI allocates its handle.
/// UniFFI still owns polling, cancellation, return lowering, and handle teardown.
pub(crate) fn rust_future_new<F, T, UT>(future: F, tag: UT) -> Handle
where
    F: Future<Output = Result<T, LiftArgsError>> + Send + 'static,
    T: LowerReturn<UT> + Send + 'static,
    UT: Send + 'static,
    T::ReturnType: FutureHandle,
{
    T::ReturnType::allocate(Box::pin(future), tag)
}

/// Dispatches the constructor for UniFFI's supported FFI return types.
/// UniFFI 0.28 exposes the constructor while keeping its allocation trait private.
pub(crate) trait FutureHandle: Sized {
    /// Passes the boxed future to UniFFI using the concrete ABI return type.
    fn allocate<T, UT>(future: BoxFuture<'static, Result<T, LiftArgsError>>, tag: UT) -> Handle
    where
        T: LowerReturn<UT, ReturnType = Self> + Send + 'static,
        UT: Send + 'static;
}

macro_rules! impl_future_handle {
    ($($ffi_type:ty),+ $(,)?) => {
        $(
            impl FutureHandle for $ffi_type {
                fn allocate<T, UT>(future: BoxFuture<'static, Result<T, LiftArgsError>>, tag: UT) -> Handle
                where
                    T: LowerReturn<UT, ReturnType = Self> + Send + 'static,
                    UT: Send + 'static,
                {
                    uniffi_runtime::rust_future_new(future, tag)
                }
            }
        )+
    };
}

impl_future_handle!(
    u8,
    i8,
    u16,
    i16,
    u32,
    i32,
    u64,
    i64,
    f32,
    f64,
    *const std::ffi::c_void,
    RustBuffer,
    (),
);

#[cfg(test)]
mod tests {
    use std::{cell::Cell, future::pending};

    use uniffi_runtime::{
        rust_future_cancel, rust_future_complete, rust_future_free, rust_future_poll,
        RustCallStatus, RustCallStatusCode, RustFuturePoll,
    };

    use super::rust_future_new;
    use crate::UniFfiTag;

    thread_local! {
        static POLL_RESULT: Cell<Option<RustFuturePoll>> = const { Cell::new(None) };
    }

    /// Records the continuation result on the test thread.
    extern "C" fn notify(_: u64, result: RustFuturePoll) {
        POLL_RESULT.with(|slot| slot.set(Some(result)));
    }

    /// Checks that boxing preserves the value and status delivered on completion.
    #[test]
    fn lowers_ready_future_result() {
        let handle = rust_future_new(async { Ok(17_u64) }, UniFfiTag);
        let mut status = RustCallStatus::default();

        // SAFETY: The handle's FFI return type is u64. It stays live until free.
        let value = unsafe {
            rust_future_poll::<u64, UniFfiTag>(handle, notify, 0);
            let value = rust_future_complete::<u64, UniFfiTag>(handle, &mut status);
            rust_future_free::<u64, UniFfiTag>(handle);
            value
        };

        assert_eq!(POLL_RESULT.with(Cell::take), Some(RustFuturePoll::Ready));
        assert!(matches!(status.code, RustCallStatusCode::Success));
        assert_eq!(value, 17);
    }

    /// Checks that cancellation wakes the foreign continuation of a pending future.
    #[test]
    fn wakes_pending_future_on_cancel() {
        let handle = rust_future_new(pending::<Result<u64, _>>(), UniFfiTag);
        let mut status = RustCallStatus::default();

        // SAFETY: The handle's FFI return type is u64. It stays live until free.
        let initial = unsafe {
            rust_future_poll::<u64, UniFfiTag>(handle, notify, 0);
            let initial = POLL_RESULT.with(Cell::take);
            rust_future_cancel::<u64, UniFfiTag>(handle);
            rust_future_complete::<u64, UniFfiTag>(handle, &mut status);
            rust_future_free::<u64, UniFfiTag>(handle);
            initial
        };

        assert_eq!(initial, None);
        assert_eq!(POLL_RESULT.with(Cell::take), Some(RustFuturePoll::Ready));
        assert!(matches!(status.code, RustCallStatusCode::Cancelled));
    }
}
