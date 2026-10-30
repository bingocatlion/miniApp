//! Build-time generated metadata for the static RPC stub catalog.
//!
//! The descriptor table is derived from the checked-in manifest. It describes
//! routing policy only; `ApiMethodId` remains a fixed wire discriminator and
//! is never persisted as business or authentication state.

/// Authentication policy declared by the generated RPC manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthPolicy {
    Authenticated,
    PublicBootstrap,
}

/// Business implementation state declared by the generated RPC manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImplementationStatus {
    Unsupported,
    Partial,
    Implemented,
}

/// Immutable gateway metadata for a catalogued RPC method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodDescriptor {
    pub method_id: i32,
    pub wire_name: &'static str,
    /// Module-level runtime registration owner declared by the source manifest.
    pub owner: &'static str,
    pub auth_policy: AuthPolicy,
    pub mutating: bool,
    pub status: ImplementationStatus,
}

impl MethodDescriptor {
    /// Convert the manifest authentication policy to the gateway boolean.
    pub const fn requires_auth(self) -> bool {
        matches!(self.auth_policy, AuthPolicy::Authenticated)
    }
}

include!(concat!(env!("OUT_DIR"), "/rpc_method_descriptors.rs"));

/// Look up a generated descriptor by its fixed protocol method ID.
pub fn find_method_descriptor(method_id: i32) -> Option<&'static MethodDescriptor> {
    METHOD_DESCRIPTORS
        .iter()
        .find(|descriptor| descriptor.method_id == method_id)
}
