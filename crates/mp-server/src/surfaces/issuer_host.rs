//! Request authority shared by OAuth device proof and issuer discovery.

use actix_web::{
    http::{header::HOST, uri::Authority},
    HttpRequest,
};

/// Extracts the single presented HTTPS authority without forwarded-header substitution.
pub(super) fn request_host(request: &HttpRequest) -> Option<String> {
    let mut hosts = request.headers().get_all(HOST);
    let uri_authority = request.uri().authority();
    let Some(header) = hosts.next() else {
        return issuer_hostname(uri_authority?);
    };
    if hosts.next().is_some() {
        return None;
    }
    let authority = header.to_str().ok()?.parse::<Authority>().ok()?;
    let host = issuer_hostname(&authority)?;
    if uri_authority.is_some_and(|uri| issuer_hostname(uri).as_deref() != Some(host.as_str())) {
        return None;
    }
    Some(host)
}

/// Canonicalizes an HTTPS authority while rejecting userinfo and other ports.
fn issuer_hostname(authority: &Authority) -> Option<String> {
    let host = authority.host().to_ascii_lowercase();
    let value = authority.as_str();
    (value.eq_ignore_ascii_case(&host) || value.eq_ignore_ascii_case(&format!("{host}:443")))
        .then_some(host)
}
