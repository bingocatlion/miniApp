//! Owl SDK C ABI core (`mp_sdk_ffi_*`).
//!
//! One `extern "C"` surface shared by the HarmonyOS binding (C ABI → NAPI → ArkTS, `bindings.md` §6)
//! and the Dart FFI binding (`bindings.md` §7). Every value crossing the boundary is a UTF-8 JSON
//! string; the SDK instance is the opaque handle [`MpSdkHandle`].
//!
//! Layering (one-way dependencies, top to bottom):
//!
//! ```text
//! ffi        extern "C" functions: null / UTF-8 checks, catch_unwind, string ownership
//!  └─ kernel  SdkKernel trait (the seam the real MpSdk facade plugs into) + factory registry
//!      ├─ mock      fixture kernel (feature `mock-kernel`)
//!      ├─ real      platform SDK adapter (feature `real-kernel`)
//!      ├─ callbacks exactly-once Completion, EventSink
//!      ├─ ports     host Port callback bridge with the blocking-pool thread assertion (BD-04)
//!      └─ threading blocking-pool marker and ThreadPolicy
//! error / strings  shared leaf helpers (error codes, fail bodies, C string conversion, log scrubbing)
//! ```
//!
//! Memory rules (mirrored in `mp_sdk.h`):
//! - strings returned by the SDK (`readiness_json`, `ticket_of`, `err_json`) are owned by the caller
//!   and MUST be released with [`ffi::mp_sdk_ffi_free_string`];
//! - strings passed to callbacks are borrowed for the duration of the callback only;
//! - a Port callback that writes `*resp_json` allocates it with C `malloc`; the SDK frees it with `free`.

pub mod callbacks;
pub mod error;
pub mod ffi;
pub mod kernel;
#[cfg(feature = "mock-kernel")]
pub mod mock;
pub mod ports;
#[cfg(all(feature = "real-kernel", not(feature = "mock-kernel")))]
mod real;
pub mod strings;
pub mod threading;

pub use ffi::*;
