pub mod mock;
pub mod traits;

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
mod certificate;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub mod iroh_native;

#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub use super::certificate_identity::P2pCertificateIdentity;
#[cfg(all(feature = "p2p-iroh", not(target_arch = "wasm32")))]
pub use iroh_native::IrohNativeP2pTransport;
pub use mock::MockP2pTransport;
pub use traits::{P2pDeliveryAck, P2pTransport, P2pTransportCapability, P2pTransportEnvelope};
