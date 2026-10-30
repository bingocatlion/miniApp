//! Compile check for the generated SDK management methods before mp-sdk-core exists (f1 task 4.3).
//! f6 replaces this with `cargo check -p mp-sdk-core --features management`.
#![allow(dead_code)]

#[path = "../../../sdk/core/src/management/generated/dev.rs"]
mod dev;
#[path = "../../../sdk/core/src/management/generated/ops.rs"]
mod ops;
#[path = "../../../sdk/core/src/management/generated/tenant.rs"]
mod tenant;

use mp_contract::{MethodSpec, Transport};

/// Transport that only checks a method's static contract, then fails.
struct Probe;
impl Transport for Probe {
    type Error = String;
    async fn call<M: MethodSpec>(
        &self,
        path_args: &[&str],
        _body: M::Req,
    ) -> Result<M::Resp, String> {
        assert_eq!(path_args.len(), M::PATH_PARAMS.len());
        Err(format!("{} {}", M::ID, M::PATH))
    }
}

fn main() {
    let fut = tenant::reviews::decide(&Probe, "rev_1", serde_json::json!({}));
    drop(fut);
    let _login = ops::auth::login::<Probe>;
    let _list = dev::orgs::list::<Probe>;
}
