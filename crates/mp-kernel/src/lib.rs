//! Platform primitives shared across service domains.

pub mod device_certificate;
pub mod ids;
pub mod im_call_device_key_proof;
#[cfg(feature = "clock")]
pub mod im_device_profile;
pub mod im_device_proof;
pub mod im_file_id;
pub mod im_push;
pub mod im_session;
#[cfg(feature = "kms")]
pub mod kms;

#[cfg(feature = "clock")]
pub mod clock;
pub mod host_key;
pub mod host_signature;
pub mod identity_derivation;
pub mod manifest_rotation;
