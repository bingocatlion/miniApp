//! API contract for mp-platform.
//!
//! `generated.rs` is produced by `scripts/gen-sdk.mjs` from `docs/detailed-design/api/catalog.md`
//! and must not be edited by hand. This file holds the hand-written runtime pieces it relies on.

use serde::{Deserialize, Serialize};

pub mod generated;
pub use generated::*;

/// Release identity of the API contract compiled into this artifact.
pub const CONTRACT_RELEASE_ID: &str = env!("MP_CONTRACT_RELEASE_ID");

#[cfg(feature = "server")]
pub mod server;

/// API surface a route is mounted on. Path prefixes follow `_conventions/api-conventions.md` §1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Surface {
    Public,
    Dev,
    Tenant,
    Admin,
    Dist,
    Oauth,
    Open,
}

impl Surface {
    /// URL prefix placed before the catalog path.
    ///
    /// Host SDK call sites evaluate their allowed surface prefix at compile time.
    #[inline]
    pub const fn prefix(self) -> &'static str {
        match self {
            Surface::Public => "/api/v1/public",
            Surface::Dev => "/api/v1/dev",
            Surface::Tenant => "/api/v1/tenant",
            Surface::Admin => "/api/v1/admin",
            Surface::Dist => "/v1/dist",
            Surface::Oauth => "",
            Surface::Open => "/v1/open",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

/// Static description of one routed (method, surface) pair.
#[derive(Debug, Clone, Copy)]
pub struct MethodInfo {
    pub id: &'static str,
    pub method: HttpMethod,
    pub path: &'static str,
    pub surface: Surface,
    pub idempotent: bool,
}

impl MethodInfo {
    /// Full request path including the surface prefix.
    #[inline]
    pub fn full_path(&self) -> String {
        format!("{}{}", self.surface.prefix(), self.path)
    }
}

/// Compile-time contract of one method on one surface.
pub trait MethodSpec {
    const ID: &'static str;
    const METHOD: HttpMethod;
    /// Path relative to the surface prefix, actix syntax (`{param}`).
    const PATH: &'static str;
    const SURFACE: Surface;
    const IDEMPOTENT: bool;
    /// The input is an explicitly typed URL-encoded GET query.
    const TYPED_QUERY: bool = false;
    /// Path parameter names in order of appearance; they become positional arguments.
    const PATH_PARAMS: &'static [&'static str];
    type Req: Serialize + for<'de> Deserialize<'de>;
    type Resp: Serialize + for<'de> Deserialize<'de>;
}

/// Request or response with no fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Empty {}

/// Decodes an explicit null as `None` while requiring the wire field to be present.
fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

/// Client transport the generated SDK management methods call (implemented by mp-sdk-core's pipeline, f6).
pub trait Transport {
    type Error;
    /// Sends method `M` with its path arguments (in `M::PATH_PARAMS` order) and body.
    fn call<M: MethodSpec>(
        &self,
        path_args: &[&str],
        body: M::Req,
    ) -> impl std::future::Future<Output = Result<M::Resp, Self::Error>>;
}
