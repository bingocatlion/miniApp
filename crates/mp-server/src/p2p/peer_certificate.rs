//! Compatibility exports for the shared P2P certificate authority.

pub use mp_im::p2p::peer_certificate::{P2pCallCertificateAuthority, PeerRegistrationAuthority};

#[cfg(feature = "diesel-backend")]
pub use mp_im::p2p::peer_certificate::postgres::PostgresPeerRegistrationAuthority;
#[cfg(feature = "diesel-backend")]
pub(crate) use mp_im::p2p::peer_certificate::postgres::{
    read_registered_certificate, registered_certificate_is_active, PeerCertificateScope,
};
