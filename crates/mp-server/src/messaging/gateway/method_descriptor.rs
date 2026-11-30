//! Build-time generated metadata for the RPC catalog.
//!
//! The descriptor table is derived from the checked-in manifests. It describes
//! routing policy only; `ApiMethodId` remains a fixed wire discriminator and
//! is never persisted as business or authentication state.

pub use mp_im::routing::rpc_descriptor::{AuthPolicy, ImplementationStatus, MethodDescriptor};

include!(concat!(env!("OUT_DIR"), "/rpc_method_descriptors.rs"));

/// Look up a generated descriptor by its fixed protocol method ID.
pub fn find_method_descriptor(method_id: i32) -> Option<&'static MethodDescriptor> {
    METHOD_DESCRIPTORS
        .iter()
        .find(|descriptor| descriptor.method_id == method_id)
}
