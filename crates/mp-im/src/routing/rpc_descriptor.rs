//! Metadata supplied by an IM host for its RPC method catalog.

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
