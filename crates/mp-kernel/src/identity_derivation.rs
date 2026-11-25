//! Stable tenant-scoped identifiers for devices and OAuth subjects.

use data_encoding::BASE32_NOPAD;
use ring::hmac::{Context, Key, Tag, HMAC_SHA256};

/// Derive a storage identifier from the device ID's UTF-8 bytes.
pub fn device_hash(key: &[u8; 32], device_id: &str) -> [u8; 32] {
    sign(key, b"dev\0", &[device_id.as_bytes()])
        .as_ref()
        .try_into()
        .expect("HMAC-SHA256 produces 32 bytes")
}

/// Derive a pairwise subject from user and miniapp UUID bytes in network order.
pub fn openid(key: &[u8; 32], user_id: &[u8; 16], miniapp_id: &[u8; 16]) -> String {
    encode_subject("o_", sign(key, b"oid\0", &[user_id, miniapp_id]))
}

/// Derive an organization subject from user and organization UUID bytes in network order.
pub fn unionid(key: &[u8; 32], user_id: &[u8; 16], org_id: &[u8; 16]) -> String {
    encode_subject("u_", sign(key, b"uid\0", &[user_id, org_id]))
}

/// Keep the domain prefix in the authenticated bytes and preserve input ordering.
fn sign(key: &[u8; 32], domain: &[u8], inputs: &[&[u8]]) -> Tag {
    let mut context = Context::with_key(&Key::new(HMAC_SHA256, key));
    context.update(domain);
    for input in inputs {
        context.update(input);
    }
    context.sign()
}

/// Encode a 26-character uppercase RFC 4648 prefix of the MAC.
fn encode_subject(prefix: &str, tag: Tag) -> String {
    let encoded = BASE32_NOPAD.encode(tag.as_ref());
    format!("{prefix}{}", &encoded[..26])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matches independent HMAC and RFC 4648 vectors and keeps target and tenant domains separate.
    #[test]
    fn should_differ_across_domain_prefixes() {
        let key = [0x31; 32];
        let user = 1_u128.to_be_bytes();
        let target = 2_u128.to_be_bytes();
        assert_eq!(
            hex::encode(device_hash(&key, "fixture-device")),
            "421208f293c9cba95937931b29f987950f0e859e6d677c07ba8a134ff5534c02"
        );
        assert_eq!(openid(&key, &user, &target), "o_YE75NVF2BLR4L62UHY4LABGTX4");
        assert_eq!(
            unionid(&key, &user, &target),
            "u_CRWDFTQL5XWSBLZOEJSQZYKLFU"
        );
        let same_input = [user, target].concat();
        assert_ne!(
            device_hash(&key, std::str::from_utf8(&same_input).unwrap()).as_slice(),
            hex::decode("c13fd6d4ba0ae3c5fb543e38b004d3bf225bf1704e0e29def2aa324b5d0eb194")
                .unwrap()
                .as_slice()
        );
        assert_ne!(
            openid(&key, &user, &target),
            openid(&key, &user, &3_u128.to_be_bytes())
        );
        assert_ne!(
            unionid(&key, &user, &target),
            unionid(&[0x32; 32], &user, &target)
        );
    }
}
