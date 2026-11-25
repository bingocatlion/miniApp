//! RPC Authentication Checker Module
//!
//! This module provides authentication checking functionality for RPC methods.
//! It allows configuring which methods require user authentication and which
//! are publicly accessible (e.g., handshake methods).
//!
//! # Requirements
//! - 5.1: Allow specifying whether methods require authentication
//! - 5.2: Return 401 error for unauthenticated requests to protected methods
//! - 5.3: Process public methods normally without authentication
//! - 5.4: Provide default list of public methods (handshake-related)
//! - 5.5: Allow customizing authentication check logic through a trait

use crate::protocol::ApiMethodId;
use crate::rpc_context::RpcContext;
use std::collections::HashSet;

/// Authentication checker trait for RPC methods.
///
/// This trait allows customizing the authentication logic for RPC methods.
/// Implementations can define which methods require authentication and
/// how to verify authentication status.
///
/// # Example
/// ```
/// use mp_im_protocol::server::AuthChecker;
/// use mp_im_protocol::RpcContext;
///
/// struct CustomAuthChecker;
///
/// impl AuthChecker for CustomAuthChecker {
///     fn requires_auth(&self, method_id: i32) -> bool {
///         // Custom logic: all methods except 1000-1999 require auth
///         method_id < 1000 || method_id >= 2000
///     }
///
///     fn is_authenticated(&self, context: &RpcContext) -> bool {
///         // Custom logic: check user_id and additional criteria
///         context.user_id().is_some()
///     }
/// }
/// ```
pub trait AuthChecker: Send + Sync {
    /// Returns true if the given method requires authentication.
    ///
    /// # Arguments
    /// * `method_id` - The method identifier to check
    ///
    /// # Returns
    /// `true` if the method requires authentication, `false` otherwise
    fn requires_auth(&self, method_id: i32) -> bool;

    /// Returns true if the given context represents an authenticated request.
    ///
    /// # Arguments
    /// * `context` - The RPC context to check
    ///
    /// # Returns
    /// `true` if the request is authenticated, `false` otherwise
    fn is_authenticated(&self, context: &RpcContext) -> bool;

    /// Checks if a request is authorized to call a method.
    ///
    /// This is a convenience method that combines `requires_auth` and `is_authenticated`.
    ///
    /// # Arguments
    /// * `method_id` - The method identifier
    /// * `context` - The RPC context
    ///
    /// # Returns
    /// `true` if the request is authorized (either method is public or request is authenticated)
    fn is_authorized(&self, method_id: i32, context: &RpcContext) -> bool {
        !self.requires_auth(method_id) || self.is_authenticated(context)
    }
}

/// Default authentication checker implementation.
///
/// This implementation provides sensible defaults:
/// - `auth.importWebTokenAuthorization` is public (the wire2 Noise handshake is not an RPC)
/// - All other methods require authentication
/// - Authentication is verified by checking if user_id is present in the context
///
/// # Example
/// ```
/// use mp_im_protocol::server::{AuthChecker, DefaultAuthChecker};
/// use mp_im_protocol::RpcContext;
///
/// let checker = DefaultAuthChecker::new();
///
/// // Token import is the only public RPC; retired ECDH handshake ids are no longer public
/// assert!(!checker.requires_auth(mp_im_protocol::protocol::ApiMethodId::ApiAuthImportwebtokenauthorization as i32));
/// assert!(checker.requires_auth(0x20000001)); // retired ECDH_CLIENT_HELLO
///
/// // Other methods require auth
/// assert!(checker.requires_auth(1001));
/// ```
pub struct DefaultAuthChecker {
    public_methods: HashSet<i32>,
}

impl DefaultAuthChecker {
    /// Creates a new DefaultAuthChecker with the default public method list.
    ///
    /// The default public method is `auth.importWebTokenAuthorization`. The wire2 Noise handshake is not an
    /// RPC (it runs in HS_* frames before any REQUEST), so no handshake constructor ids are listed.
    pub fn new() -> Self {
        let mut public_methods = HashSet::new();
        public_methods.insert(ApiMethodId::ApiAuthImportwebtokenauthorization as i32);

        Self { public_methods }
    }

    /// Creates a new DefaultAuthChecker with a custom list of public methods.
    ///
    /// # Arguments
    /// * `public_methods` - Set of method IDs that don't require authentication
    ///
    /// # Example
    /// ```
    /// use mp_im_protocol::server::{AuthChecker, DefaultAuthChecker};
    /// use std::collections::HashSet;
    ///
    /// let mut public_methods = HashSet::new();
    /// public_methods.insert(1000);
    /// public_methods.insert(1001);
    ///
    /// let checker = DefaultAuthChecker::with_public_methods(public_methods);
    /// assert!(!checker.requires_auth(1000));
    /// assert!(checker.requires_auth(2000));
    /// ```
    pub fn with_public_methods(public_methods: HashSet<i32>) -> Self {
        Self { public_methods }
    }

    /// Adds a method to the public methods list.
    ///
    /// # Arguments
    /// * `method_id` - The method ID to add to the public list
    pub fn add_public_method(&mut self, method_id: i32) {
        self.public_methods.insert(method_id);
    }

    /// Removes a method from the public methods list.
    ///
    /// # Arguments
    /// * `method_id` - The method ID to remove from the public list
    pub fn remove_public_method(&mut self, method_id: i32) {
        self.public_methods.remove(&method_id);
    }

    /// Returns a reference to the set of public methods.
    pub fn public_methods(&self) -> &HashSet<i32> {
        &self.public_methods
    }
}

impl Default for DefaultAuthChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl AuthChecker for DefaultAuthChecker {
    fn requires_auth(&self, method_id: i32) -> bool {
        !self.public_methods.contains(&method_id)
    }

    fn is_authenticated(&self, context: &RpcContext) -> bool {
        context.user_id().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_retired_ecdh_handshake_ids_are_not_public_rpc_methods() {
        let checker = DefaultAuthChecker::new();

        // wire2: the handshake runs in HS_* frames; the retired ECDH constructor ids are ordinary
        // (unknown, protected) method ids now.
        for retired in [0x2000_0001, 0x2000_0003, 0x2000_0004] {
            assert!(checker.requires_auth(retired));
        }
        assert!(!checker.requires_auth(ApiMethodId::ApiAuthImportwebtokenauthorization as i32));
    }

    #[test]
    fn test_default_auth_checker_other_methods_protected() {
        let checker = DefaultAuthChecker::new();

        // Other methods should require auth
        assert!(checker.requires_auth(1001));
        assert!(checker.requires_auth(2001));
        assert!(checker.requires_auth(0x2000_0002)); // retired ECDH_SERVER_HELLO id
        assert!(checker.requires_auth(0x2000_0005)); // retired REAUTH_REQUIRED id
    }

    #[test]
    fn test_default_auth_checker_is_authenticated() {
        let checker = DefaultAuthChecker::new();

        // Context with user_id is authenticated
        let authenticated_context = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(Some(1001))
            .request_id(1)
            .method_id(1001)
            .build();

        assert!(checker.is_authenticated(&authenticated_context));

        // Context without user_id is not authenticated
        let unauthenticated_context = RpcContext::builder()
            .connection_id("conn-2".to_string())
            .session_id(101)
            .device_id(201)
            .user_id(None)
            .request_id(2)
            .method_id(1001)
            .build();

        assert!(!checker.is_authenticated(&unauthenticated_context));
    }

    #[test]
    fn test_default_auth_checker_is_authorized() {
        let checker = DefaultAuthChecker::new();

        // Public method with unauthenticated context is authorized
        let unauthenticated_context = RpcContext::builder()
            .connection_id("conn-1".to_string())
            .session_id(100)
            .device_id(200)
            .user_id(None)
            .request_id(1)
            .method_id(ApiMethodId::ApiAuthImportwebtokenauthorization as i32)
            .build();

        assert!(checker.is_authorized(
            ApiMethodId::ApiAuthImportwebtokenauthorization as i32,
            &unauthenticated_context
        ));

        // Protected method with unauthenticated context is not authorized
        assert!(!checker.is_authorized(1001, &unauthenticated_context));

        // Protected method with authenticated context is authorized
        let authenticated_context = RpcContext::builder()
            .connection_id("conn-2".to_string())
            .session_id(101)
            .device_id(201)
            .user_id(Some(1001))
            .request_id(2)
            .method_id(1001)
            .build();

        assert!(checker.is_authorized(1001, &authenticated_context));
    }

    #[test]
    fn test_custom_public_methods() {
        let mut public_methods = HashSet::new();
        public_methods.insert(1000);
        public_methods.insert(1001);

        let checker = DefaultAuthChecker::with_public_methods(public_methods);

        assert!(!checker.requires_auth(1000));
        assert!(!checker.requires_auth(1001));
        assert!(checker.requires_auth(1002));
        assert!(checker.requires_auth(0x2000_0001)); // retired ECDH_CLIENT_HELLO id
    }

    #[test]
    fn test_add_remove_public_method() {
        let mut checker = DefaultAuthChecker::new();

        // Initially, method 1000 requires auth
        assert!(checker.requires_auth(1000));

        // Add it to public methods
        checker.add_public_method(1000);
        assert!(!checker.requires_auth(1000));

        // Remove it from public methods
        checker.remove_public_method(1000);
        assert!(checker.requires_auth(1000));
    }

    #[test]
    fn test_public_methods_getter() {
        let checker = DefaultAuthChecker::new();
        let public_methods = checker.public_methods();

        // wire2: the retired ECDH handshake ids are no longer public RPC methods
        for retired in [0x2000_0001, 0x2000_0003, 0x2000_0004] {
            assert!(!public_methods.contains(&retired));
        }
        // Public bootstrap added upstream (web-token import); test updated in migration S2 when the
        // `server` feature started compiling this module in the workspace build.
        assert!(public_methods.contains(&(ApiMethodId::ApiAuthImportwebtokenauthorization as i32)));
        assert_eq!(public_methods.len(), 1);
    }
}
